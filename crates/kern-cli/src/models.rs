//! Which model to open: the ones on this computer, how well each one fits, and which one to get.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::{env, fs, thread};

use directories::BaseDirs;
use kern_llm::{HttpBackend, Machine, ModelFile, Place, ServerOptions};

use crate::config::{Config, Server};
use crate::language::t;
use crate::projects;

const CHOICE: &str = "model";
const FOLDERS: &str = "model-folders";
/// Folders inside folders, as in the cache of Hugging Face.
const DEPTH: usize = 6;
/// A model may be in a folder full of other things.
const MOST_ENTRIES: usize = 20_000;
/// The model must be comfortable with at least this much context.
const WORKING_CONTEXT: usize = 8192;

/// A model worth getting. All of them call tools, have an open licence and need no account to download.
#[derive(Debug, PartialEq)]
pub struct Suggestion {
    pub name: &'static str,
    /// Words that every version of this model has in its names.
    family: &'static str,
    size_label: &'static str,
    pub bytes: u64,
    /// Memory for each token of context.
    cache: u64,
    /// Billions of weights used for each token, which is what makes a processor slow.
    active: f32,
    pub file: &'static str,
    pub page: &'static str,
}

/// From the smallest to the largest.
pub static SUGGESTIONS: [Suggestion; 4] = [
    Suggestion {
        name: "Qwen3.5 2B",
        family: "qwen3.5",
        size_label: "2b",
        bytes: 1_280_000_000,
        cache: 32 * 1024,
        active: 2.0,
        file: "Qwen3.5-2B-Q4_K_M.gguf",
        page: "https://huggingface.co/unsloth/Qwen3.5-2B-GGUF",
    },
    Suggestion {
        name: "Qwen3.5 4B",
        family: "qwen3.5",
        size_label: "4b",
        bytes: 3_010_000_000,
        cache: 32 * 1024,
        active: 4.0,
        file: "Qwen_Qwen3.5-4B-Q4_K_M.gguf",
        page: "https://huggingface.co/bartowski/Qwen_Qwen3.5-4B-GGUF",
    },
    Suggestion {
        name: "Qwen3.5 9B",
        family: "qwen3.5",
        size_label: "9b",
        bytes: 6_170_000_000,
        cache: 32 * 1024,
        active: 9.0,
        file: "Qwen_Qwen3.5-9B-Q4_K_M.gguf",
        page: "https://huggingface.co/bartowski/Qwen_Qwen3.5-9B-GGUF",
    },
    Suggestion {
        name: "Qwen3.6 35B A3B",
        family: "qwen3.6",
        size_label: "35b",
        bytes: 20_500_000_000,
        cache: 32 * 1024,
        active: 3.0,
        file: "Qwen3.6-35B-A3B-Q4_K_M.gguf",
        page: "https://huggingface.co/ggml-org/Qwen3.6-35B-A3B-GGUF",
    },
];

impl Suggestion {
    fn place(&self, machine: &Machine) -> Place {
        machine.place(Machine::needed(self.bytes, self.cache, WORKING_CONTEXT))
    }

    /// Whether this file is the suggested model, or was made from it.
    pub fn is(&self, model: &ModelFile) -> bool {
        let words = |text: &str| -> Vec<String> {
            text.split(|c: char| !c.is_ascii_alphanumeric() && c != '.').map(String::from).collect()
        };
        words(&model.names).iter().any(|word| word == self.size_label) && model.names.contains(self.family)
    }
}

/// The largest model that is still quick on this computer.
pub fn recommend(machine: &Machine) -> &'static Suggestion {
    let quick = |model: &&Suggestion| match model.place(machine) {
        Place::Card => true,
        // On the processor, a few billion weights per token is the most that anyone would wait for.
        Place::Split | Place::Memory => model.active <= 4.0,
        Place::Tight | Place::TooBig => false,
    };
    SUGGESTIONS.iter().rfind(quick).unwrap_or(&SUGGESTIONS[0])
}

/// A model found on this computer.
pub struct Found {
    pub model: ModelFile,
    pub place: Place,
    pub recommended: bool,
}

pub struct Models {
    data: PathBuf,
    /// What the person wrote in the settings, which wins over what Kern would choose.
    server: Server,
    url: String,
    /// The person asked for this address, so there is nothing to choose.
    fixed_url: bool,
    chosen: Mutex<Option<PathBuf>>,
    machine: Arc<OnceLock<Machine>>,
}

impl Models {
    /// Starts measuring the computer in the background, unless the person already has a server.
    pub fn new(config: &Config, data: &Path) -> Self {
        let fixed_url = config.url.is_some();
        let saved = || {
            let path = PathBuf::from(fs::read_to_string(data.join(CHOICE)).ok()?.trim());
            path.is_file().then_some(path)
        };
        let chosen = config.server.model.clone().or_else(|| if fixed_url { None } else { saved() });
        let machine = Arc::new(OnceLock::new());
        if !fixed_url {
            let (machine, binary) = (machine.clone(), config.server.binary.clone());
            thread::spawn(move || {
                machine.get_or_init(|| Machine::measure(&binary));
            });
        }
        Self {
            data: data.into(),
            server: config.server.clone(),
            url: config.url().into(),
            fixed_url,
            chosen: Mutex::new(chosen),
            machine,
        }
    }

    pub fn machine(&self) -> &Machine {
        self.machine.get_or_init(|| Machine::measure(&self.server.binary))
    }

    pub fn chosen(&self) -> Option<PathBuf> {
        self.chosen.lock().unwrap().clone()
    }

    /// Address of the server that the person starts, used while no model is chosen.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// There is no model to talk to until the person picks one.
    pub fn missing(&self) -> bool {
        !self.fixed_url && self.chosen().is_none() && !HttpBackend::new(&self.url).healthy()
    }

    /// Uses this model from now on, also the next time Kern opens.
    pub fn choose(&self, path: &Path) -> std::io::Result<()> {
        *self.chosen.lock().unwrap() = Some(path.into());
        fs::write(self.data.join(CHOICE), path.display().to_string())
    }

    /// How to open the chosen model, or `None` when the person starts the server.
    pub fn options(&self) -> Option<ServerOptions> {
        let path = self.chosen()?;
        let plan = ModelFile::read(&path).map(|model| self.machine().plan(&model));
        let (context, args) = plan.map_or((WORKING_CONTEXT, Vec::new()), |plan| (plan.context, plan.args));
        Some(ServerOptions {
            binary: self.server.binary.clone(),
            model: path,
            context: self.server.context.unwrap_or(context),
            args: if self.server.args.is_empty() { args } else { self.server.args.clone() },
            log: self.data.join("llama-server.log"),
        })
    }

    /// Models on this computer: the recommended one first, then the ones that fit better.
    pub fn find(&self) -> Vec<Found> {
        let machine = self.machine();
        let best = recommend(machine);
        let mut folders = self.folders();
        // The one in use is listed even if its folder was never told.
        folders.extend(self.chosen().and_then(|path| Some(path.parent()?.to_path_buf())));
        let mut list: Vec<Found> = search(&folders)
            .into_iter()
            .map(|model| Found { place: machine.plan(&model).place, recommended: best.is(&model), model })
            .collect();
        for found in &mut list {
            found.recommended &= found.place < Place::Tight;
        }
        list.sort_by_key(|found| (!found.recommended, found.place, Reverse(found.model.size)));
        list
    }

    /// Remembers a folder with models. Returns how many there are in it.
    pub fn add_folder(&self, folder: &Path) -> usize {
        let count = search(&[folder.into()]).len();
        let mut told = self.told();
        if count > 0 && !told.iter().any(|known| known == folder) {
            told.push(folder.into());
            let lines: Vec<String> = told.iter().map(|path| path.display().to_string()).collect();
            // Only a convenience, so nothing stops when it cannot be saved.
            let _ = fs::write(self.data.join(FOLDERS), lines.join("\n"));
        }
        count
    }

    fn told(&self) -> Vec<PathBuf> {
        let text = fs::read_to_string(self.data.join(FOLDERS)).unwrap_or_default();
        text.lines().filter(|line| !line.is_empty()).map(PathBuf::from).collect()
    }

    /// What the person told, then where other programs keep models.
    fn folders(&self) -> Vec<PathBuf> {
        let mut folders = self.told();
        folders.extend(["LLAMA_CACHE", "HF_HUB_CACHE", "HF_HOME"].iter().filter_map(env::var_os).map(PathBuf::from));
        if let Some(home) = BaseDirs::new().map(|folders| folders.home_dir().to_path_buf()) {
            let usual =
                [".cache/huggingface/hub", ".cache/llama.cpp", ".lmstudio/models", "models", "Models", "Downloads"];
            folders.extend(usual.map(|name| home.join(name)));
        }
        folders
    }

    /// Where to put a new model: a folder that Kern already looks at.
    pub fn home(&self) -> PathBuf {
        let usual = || BaseDirs::new().map(|folders| folders.home_dir().join("models"));
        self.told().into_iter().next().or_else(usual).unwrap_or_default()
    }

    /// Name of the model and the details for the person.
    pub fn about(&self) -> (String, String) {
        match self.chosen() {
            Some(path) => {
                let name = ModelFile::read(&path)
                    .map_or_else(|| path.file_stem().unwrap_or_default().to_string_lossy().into(), |m| m.name());
                (name, format!("{}\n{}", path.display(), t().opens_on_demand))
            }
            None => (t().server_model.into(), (t().server_at)(&self.url)),
        }
    }
}

fn search(folders: &[PathBuf]) -> Vec<ModelFile> {
    let (mut seen, mut models) = (HashSet::new(), Vec::new());
    for folder in folders {
        let mut left = MOST_ENTRIES;
        walk(folder, DEPTH, &mut left, &mut |path| {
            // The cache of Hugging Face has links to the same file.
            if seen.insert(fs::canonicalize(path).unwrap_or_else(|_| path.into())) {
                models.extend(ModelFile::read(path));
            }
        });
    }
    models
}

fn walk(folder: &Path, depth: usize, left: &mut usize, each: &mut impl FnMut(&Path)) {
    let Ok(entries) = fs::read_dir(folder) else { return };
    for entry in entries.flatten() {
        if *left == 0 {
            return;
        }
        *left -= 1;
        let path = entry.path();
        // Linked folders are left alone, because they may go round in circles.
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            if depth > 1 && !projects::name(&path).starts_with('.') {
                walk(&path, depth - 1, left, each);
            }
        } else if path.extension().is_some_and(|end| end.eq_ignore_ascii_case("gguf")) {
            each(&path);
        }
    }
}

/// Decimal, as download pages show it.
pub fn file_size(bytes: u64) -> String {
    (t().gigabytes)(bytes as f64 / 1e9)
}

pub fn place(place: Place) -> &'static str {
    match place {
        Place::Card => t().on_card,
        Place::Split => t().on_both,
        Place::Memory => t().in_memory,
        Place::Tight => t().tight,
        Place::TooBig => t().too_big,
    }
}

/// The computer in one line.
pub fn computer(machine: &Machine) -> String {
    let whole = |bytes: u64| (bytes as f64 / f64::from(1 << 30)).round() as usize;
    let ram = if machine.ram == 0 { t().unknown.into() } else { (t().ram)(whole(machine.ram)) };
    match &machine.card {
        Some(card) => format!("{ram}, {} ({} GB)", card.name, whole(card.memory)),
        None => format!("{ram}, {}", t().no_card),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kern_llm::Card;

    fn machine(ram: f64, card: u64) -> Machine {
        let card = (card > 0).then(|| Card { id: "Vulkan0".into(), name: "x".into(), memory: card << 30 });
        Machine { ram: (ram * f64::from(1 << 30)) as u64, card, server: true }
    }

    #[test]
    fn each_kind_of_computer_gets_its_model() {
        // The system never sees all the memory that is on the box.
        let expected = [
            (3.7, 0, "Qwen3.5 2B"),
            (5.7, 0, "Qwen3.5 2B"),
            (7.6, 0, "Qwen3.5 4B"),
            (15.4, 0, "Qwen3.5 4B"),
            (31.2, 0, "Qwen3.6 35B A3B"),
            (7.6, 4, "Qwen3.5 4B"),
            (15.4, 6, "Qwen3.5 4B"),
            (15.0, 8, "Qwen3.5 9B"),
            (15.4, 16, "Qwen3.6 35B A3B"),
            (31.2, 8, "Qwen3.6 35B A3B"),
            (31.2, 24, "Qwen3.6 35B A3B"),
        ];
        for (ram, card, name) in expected {
            assert_eq!(recommend(&machine(ram, card)).name, name, "{ram} GB, card {card} GB");
        }
    }

    #[test]
    fn versions_of_a_suggested_model_are_recognised() {
        let model =
            |names: &str| ModelFile { path: "x.gguf".into(), size: 0, names: names.into(), context: 0, cache: 0 };
        assert!(SUGGESTIONS[1].is(&model("qwen3.5 4b heretic qwen3.5 4b qwen3.5-4b-heretic.q4_k_m")));
        assert!(SUGGESTIONS[2].is(&model("raw_model 9.2b qwen3.5 9b qwen3.8-9b-distill")));
        assert!(!SUGGESTIONS[1].is(&model("qwen3 vl 8b")));
        assert!(!SUGGESTIONS[0].is(&model("qwen3.5 122b")));
    }

    /// The smallest file that passes for a model.
    fn small_model(path: &Path) {
        let mut bytes = [b"GGUF".as_slice(), &3u32.to_le_bytes(), &[0; 8], &2u64.to_le_bytes()].concat();
        let text = |text: &str| [&(text.len() as u64).to_le_bytes(), text.as_bytes()].concat();
        bytes.extend([text("general.architecture"), 8u32.to_le_bytes().into(), text("llama")].concat());
        bytes.extend([text("llama.context_length"), 4u32.to_le_bytes().into(), 4096u32.to_le_bytes().into()].concat());
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn a_folder_with_models_is_remembered_and_searched() {
        let (data, folder) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        fs::create_dir_all(folder.path().join("qwen/.hidden")).unwrap();
        small_model(&folder.path().join("qwen/a.gguf"));
        small_model(&folder.path().join("qwen/.hidden/b.gguf"));
        fs::write(folder.path().join("c.gguf"), "not a model").unwrap();
        let open = || Models::new(&Config::default(), data.path());
        assert_eq!((open().add_folder(data.path()), open().add_folder(folder.path())), (0, 1));
        assert!(open().find().iter().any(|found| found.model.path == folder.path().join("qwen/a.gguf")));
        assert_eq!(open().home(), folder.path());
    }

    #[test]
    fn the_choice_is_remembered_but_the_settings_win() {
        let data = tempfile::tempdir().unwrap();
        let file = data.path().join("a.gguf");
        fs::write(&file, "").unwrap();
        Models::new(&Config::default(), data.path()).choose(&file).unwrap();
        assert_eq!(Models::new(&Config::default(), data.path()).chosen(), Some(file.clone()));
        let config = Config { url: Some("http://127.0.0.1:9".into()), ..Config::default() };
        assert_eq!(Models::new(&config, data.path()).chosen(), None);
        let server = Server { model: Some("b.gguf".into()), context: Some(1000), ..Server::default() };
        let options = Models::new(&Config { server, ..Config::default() }, data.path()).options().unwrap();
        assert_eq!((options.model, options.context), ("b.gguf".into(), 1000));
        fs::remove_file(&file).unwrap();
        assert_eq!(Models::new(&Config::default(), data.path()).chosen(), None);
    }
}

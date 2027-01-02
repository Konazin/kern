//! Which model to open: the ones on this computer, how well each one fits, and which one to get.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::{env, fs, thread};

use directories::BaseDirs;
use kern_llm::{Endpoint, HttpBackend, Machine, ModelFile, Place, ServerOptions, newest_server};

use crate::config::{Config, Server};
use crate::download::{self, Download, Problem, Progress, Source};
use crate::endpoints::{self, Endpoints};
use crate::language::t;
use crate::projects;

const CHOICE: &str = "model";
/// Contexts chosen by the person, one `tokens<tab>model` in each line.
const CONTEXTS: &str = "contexts";
/// Less than this does not hold the instructions and one file.
pub const LEAST_CONTEXT: usize = 4096;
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
    /// Exactly this version, whatever the page has now.
    revision: &'static str,
    sha256: &'static str,
}

/// From the smallest to the largest.
pub static SUGGESTIONS: [Suggestion; 4] = [
    Suggestion {
        name: "Qwen3.5 2B",
        family: "qwen3.5",
        size_label: "2b",
        bytes: 1_280_835_840,
        cache: 32 * 1024,
        active: 2.0,
        file: "Qwen3.5-2B-Q4_K_M.gguf",
        page: "https://huggingface.co/unsloth/Qwen3.5-2B-GGUF",
        revision: "f6d5376be1edb4d416d56da11e5397a961aca8ae",
        sha256: "aaf42c8b7c3cab2bf3d69c355048d4a0ee9973d48f16c731c0520ee914699223",
    },
    Suggestion {
        name: "Qwen3.5 4B",
        family: "qwen3.5",
        size_label: "4b",
        bytes: 3_013_027_808,
        cache: 32 * 1024,
        active: 4.0,
        file: "Qwen_Qwen3.5-4B-Q4_K_M.gguf",
        page: "https://huggingface.co/bartowski/Qwen_Qwen3.5-4B-GGUF",
        revision: "4168f45a16a1290d65a4ec0fa312ae917a4c15d6",
        sha256: "13c16f426047e2de38cd075bdade4a7bcbc8c774384876f677740cda65f8a983",
    },
    Suggestion {
        name: "Qwen3.5 9B",
        family: "qwen3.5",
        size_label: "9b",
        bytes: 6_169_341_984,
        cache: 32 * 1024,
        active: 9.0,
        file: "Qwen_Qwen3.5-9B-Q4_K_M.gguf",
        page: "https://huggingface.co/bartowski/Qwen_Qwen3.5-9B-GGUF",
        revision: "182be2fd6c7bc44887d88a91cb03ff009cc9f549",
        sha256: "d784ce9eda1a5a7b51e8f705a9e6310844bf4f173654d115823c775fdea56d43",
    },
    Suggestion {
        name: "Qwen3.6 35B A3B",
        family: "qwen3.6",
        size_label: "35b",
        bytes: 20_542_732_576,
        cache: 32 * 1024,
        active: 3.0,
        file: "Qwen3.6-35B-A3B-Q4_K_M.gguf",
        page: "https://huggingface.co/ggml-org/Qwen3.6-35B-A3B-GGUF",
        revision: "52f9f9b8052fb9c8b69bba4a95eda0f319ac3d2a",
        sha256: "f4ffe03c9139e6a905a5d346f77d9fabdd179367c3280dfd005d1e75ca5ed8c8",
    },
];

impl Suggestion {
    /// Memory that it needs to work.
    pub fn needs(&self) -> u64 {
        Machine::needed(self.bytes, self.cache, WORKING_CONTEXT)
    }

    pub fn place(&self, machine: &Machine) -> Place {
        machine.place(self.needs())
    }

    fn source(&self) -> Source {
        Source {
            url: format!("{}/resolve/{}/{}", self.page, self.revision, self.file),
            bytes: self.bytes,
            sha256: self.sha256.into(),
        }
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

/// What answers the requests.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Choice {
    /// A file that Kern opens.
    File(PathBuf),
    /// A model of a server that is already open.
    Server { url: String, model: String },
}

impl Choice {
    fn load(data: &Path) -> Option<Self> {
        let text = fs::read_to_string(data.join(CHOICE)).ok()?;
        if let Some((url, model)) = text.trim().split_once('\t') {
            return Some(Self::Server { url: url.into(), model: model.into() });
        }
        let path = PathBuf::from(text.trim());
        path.is_file().then_some(Self::File(path))
    }
}

pub struct Models {
    data: PathBuf,
    /// What the person wrote in the settings, which wins over what Kern would choose.
    server: Server,
    url: String,
    /// The person asked for this address, so there is nothing to choose.
    fixed_url: bool,
    chosen: Mutex<Option<Choice>>,
    pub endpoints: Endpoints,
    machine: Arc<OnceLock<(PathBuf, Machine)>>,
    /// One at a time, shared by every tab.
    download: Mutex<Option<(&'static Suggestion, Download)>>,
}

fn measure(binary: &Path) -> (PathBuf, Machine) {
    let binary = newest_server(binary);
    let machine = Machine::measure(&binary);
    (binary, machine)
}

impl Models {
    /// Starts measuring the computer in the background, unless the person already has a server.
    pub fn new(config: &Config, data: &Path) -> Self {
        let fixed_url = config.url.is_some();
        let written = config.server.model.clone().map(Choice::File);
        let chosen = written.or_else(|| if fixed_url { None } else { Choice::load(data) });
        let machine = Arc::new(OnceLock::new());
        if !fixed_url {
            let (machine, binary) = (machine.clone(), config.server.binary.clone());
            thread::spawn(move || {
                machine.get_or_init(|| measure(&binary));
            });
        }
        Self {
            data: data.into(),
            server: config.server.clone(),
            url: config.url().into(),
            fixed_url,
            chosen: Mutex::new(chosen),
            endpoints: Endpoints::new(data),
            machine,
            download: Mutex::default(),
        }
    }

    pub fn machine(&self) -> &Machine {
        &self.found().1
    }

    /// The `llama-server` that opens the models.
    pub fn binary(&self) -> &Path {
        &self.found().0
    }

    fn found(&self) -> &(PathBuf, Machine) {
        self.machine.get_or_init(|| measure(&self.server.binary))
    }

    /// The file in use, if Kern is the one who opens the model.
    pub fn chosen(&self) -> Option<PathBuf> {
        match self.chosen.lock().unwrap().as_ref()? {
            Choice::File(path) => Some(path.clone()),
            Choice::Server { .. } => None,
        }
    }

    /// The server and the model in use, if the person chose one that is already open.
    pub fn served(&self) -> Option<(String, String)> {
        match self.chosen.lock().unwrap().as_ref()? {
            Choice::File(_) => None,
            Choice::Server { url, model } => Some((url.clone(), model.clone())),
        }
    }

    /// The server that the person starts: the chosen one, or the one that Kern looks for by itself.
    pub fn endpoint(&self) -> Endpoint {
        match self.served() {
            Some((url, model)) => self.endpoints.endpoint(&url, &model),
            None => Endpoint { url: self.url.clone(), ..Endpoint::default() },
        }
    }

    /// There is no model to talk to until the person picks one.
    pub fn missing(&self) -> bool {
        !self.fixed_url && self.chosen.lock().unwrap().is_none() && !HttpBackend::new(&self.url).healthy()
    }

    /// Uses this model from now on, also the next time Kern opens.
    pub fn choose(&self, path: &Path) -> std::io::Result<()> {
        *self.chosen.lock().unwrap() = Some(Choice::File(path.into()));
        fs::write(self.data.join(CHOICE), path.display().to_string())
    }

    /// The same, for a model of a server.
    pub fn choose_served(&self, url: &str, model: &str) -> std::io::Result<()> {
        *self.chosen.lock().unwrap() = Some(Choice::Server { url: url.into(), model: model.into() });
        fs::write(self.data.join(CHOICE), format!("{url}\t{model}"))
    }

    /// Forgets a server, and the choice of a model that was in it.
    pub fn forget_server(&self, url: &str) -> std::io::Result<()> {
        if self.served().is_some_and(|(chosen, _)| chosen == url) {
            *self.chosen.lock().unwrap() = None;
            fs::remove_file(self.data.join(CHOICE))?;
        }
        self.endpoints.forget(url)
    }

    /// How to open the chosen model, or `None` when the person starts the server.
    pub fn options(&self) -> Option<ServerOptions> {
        let path = self.chosen()?;
        let asked = self.fixed_context().or_else(|| self.context(&path));
        let plan = ModelFile::read(&path).map(|model| match asked {
            Some(context) => self.machine().plan_for(&model, context),
            None => self.machine().plan(&model),
        });
        let (context, args, compact, fill, saved) = plan
            .map_or((asked.unwrap_or(WORKING_CONTEXT), Vec::new(), false, false, 0), |plan| {
                (plan.context, plan.args, plan.compact, plan.place == Place::Split, plan.saved)
            });
        let own = !self.server.args.is_empty();
        Some(ServerOptions {
            binary: self.binary().into(),
            model: path,
            context,
            args: if own { self.server.args.clone() } else { args },
            compact: compact && !own,
            fill: fill && !own,
            saved,
            log: self.data.join("llama-server.log"),
        })
    }

    /// The context written in the settings, which wins over the one chosen on the screen.
    pub fn fixed_context(&self) -> Option<usize> {
        self.server.context
    }

    /// The context that the person chose for this model.
    pub fn context(&self, model: &Path) -> Option<usize> {
        let text = fs::read_to_string(self.data.join(CONTEXTS)).ok()?;
        let (tokens, _) =
            text.lines().filter_map(|line| line.split_once('\t')).find(|(_, path)| Path::new(path) == model)?;
        tokens.parse().ok().filter(|tokens| *tokens >= LEAST_CONTEXT)
    }

    /// `None` goes back to what Kern calculates.
    pub fn set_context(&self, model: &Path, context: Option<usize>) -> std::io::Result<()> {
        let text = fs::read_to_string(self.data.join(CONTEXTS)).unwrap_or_default();
        let others =
            text.lines().filter(|line| line.split_once('\t').is_some_and(|(_, path)| Path::new(path) != model));
        let mut lines: Vec<String> = others.map(String::from).collect();
        lines.extend(context.map(|context| format!("{context}\t{}", model.display())));
        fs::write(self.data.join(CONTEXTS), lines.join("\n"))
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

    /// Where a new model goes: a folder that Kern already looks at, the first one with part of it or with room.
    pub fn home(&self, model: &Suggestion) -> PathBuf {
        let mut folders = self.told();
        folders.extend(BaseDirs::new().map(|folders| folders.home_dir().join("models")));
        let file = |folder: &&PathBuf| folder.join(model.file);
        let started = folders.iter().find(|folder| download::already(&file(folder)) > 0);
        let room = || folders.iter().find(|folder| download::fits(&file(folder), model.bytes));
        started.or_else(room).or(folders.first()).cloned().unwrap_or_default()
    }

    /// How much of a suggestion came before and is waiting for the rest.
    pub fn already(&self, model: &Suggestion) -> u64 {
        download::already(&self.home(model).join(model.file))
    }

    /// Starts to get a model, unless one is already coming.
    pub fn download(&self, model: &'static Suggestion) {
        let start = || (model, Download::start(model.source(), self.home(model).join(model.file)));
        self.download.lock().unwrap().get_or_insert_with(start);
    }

    pub fn downloading(&self) -> Option<(&'static Suggestion, Progress)> {
        self.download.lock().unwrap().as_ref().map(|(model, download)| (*model, download.progress()))
    }

    /// Asks it to stop. The end still comes by `downloaded`.
    pub fn stop_download(&self) {
        if let Some((_, download)) = &*self.download.lock().unwrap() {
            download.stop();
        }
    }

    /// The end of the download, told only once.
    pub fn downloaded(&self) -> Option<(&'static Suggestion, Result<PathBuf, Problem>)> {
        let ended = self.download.lock().unwrap().take_if(|(_, download)| download.finished());
        ended.map(|(model, download)| (model, download.end()))
    }

    /// Stops it and waits, so nothing goes on after Kern.
    pub fn close(&self) {
        self.stop_download();
        let last = self.download.lock().unwrap().take();
        last.map(|(_, download)| download.end());
    }

    /// Name of the model and the details for the person.
    pub fn about(&self) -> (String, String) {
        if let Some((url, model)) = self.served() {
            return (model, (t().server_at)(endpoints::shown(&url)));
        }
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

/// The model that is coming, in one line.
pub fn coming(models: &Models) -> Option<String> {
    let (model, progress) = models.downloading()?;
    let left = progress.left.map_or(String::new(), |left| match left.as_secs().div_ceil(60) as usize {
        minutes @ ..90 => (t().minutes_left)(minutes),
        minutes => (t().hours_left)((minutes + 30) / 60),
    });
    Some((t().getting_model)(model.name, progress.percent(), &file_size(model.bytes), &left))
}

/// Why a model did not come, for the person.
pub fn explain(problem: &Problem, model: &Suggestion, folder: &str) -> String {
    match problem {
        Problem::Stopped => t().download_stopped.into(),
        Problem::NoCurl => (t().how_to_get)(model.file, &file_size(model.bytes), model.page, folder),
        Problem::NoRoom(needed, free) => (t().no_room)(&file_size(*needed), &file_size(*free), folder),
        Problem::Taken => t().download_taken.into(),
        Problem::Wrong => t().wrong_file.into(),
        Problem::Network(detail) => (t().download_failed)(detail),
        Problem::Disk(detail) => (t().model_not_saved)(detail),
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
        assert_eq!(open().home(&SUGGESTIONS[0]), folder.path());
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

    #[test]
    fn a_model_of_a_server_takes_the_place_of_a_file() {
        let data = tempfile::tempdir().unwrap();
        let file = data.path().join("a.gguf");
        fs::write(&file, "").unwrap();
        let open = || Models::new(&Config::default(), data.path());
        open().choose(&file).unwrap();
        open().endpoints.add("http://127.0.0.1:9", Some("k")).unwrap();
        open().choose_served("http://127.0.0.1:9", "qwen4").unwrap();
        let models = open();
        assert!(models.options().is_none() && !models.missing());
        let endpoint = models.endpoint();
        assert_eq!((endpoint.key.as_deref(), endpoint.model.as_deref()), (Some("k"), Some("qwen4")));
        assert_eq!(models.about().0, "qwen4");
        models.forget_server("http://127.0.0.1:9").unwrap();
        assert!(open().served().is_none() && open().chosen().is_none());
        open().choose(&file).unwrap();
        assert_eq!(open().chosen(), Some(file));
    }

    #[test]
    fn each_model_remembers_its_context() {
        let data = tempfile::tempdir().unwrap();
        let (a, b) = (data.path().join("a.gguf"), data.path().join("b.gguf"));
        let models = Models::new(&Config::default(), data.path());
        models.set_context(&a, Some(24576)).unwrap();
        models.set_context(&b, Some(8192)).unwrap();
        models.set_context(&a, Some(23000)).unwrap();
        assert_eq!((models.context(&a), models.context(&b)), (Some(23000), Some(8192)));
        fs::write(&a, "").unwrap();
        models.choose(&a).unwrap();
        assert_eq!(models.options().unwrap().context, 23000);
        models.set_context(&a, None).unwrap();
        assert_eq!((models.context(&a), models.context(&b)), (None, Some(8192)));
    }
}

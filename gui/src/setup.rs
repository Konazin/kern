//! The first time that someone opens Kern: the model, then the folder.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};
use std::{env, fs, io, thread};

use kern_cli::config::Config;
use kern_cli::models::{self, Models, SUGGESTIONS, Suggestion, recommend};
use kern_llm::{Machine, Place};
use slint::Color;

use crate::Offer;
use crate::words::words;

/// How long the demo pretends to download.
const SHAM: Duration = Duration::from_secs(14);
const EXAMPLE: [(&str, &str); 3] = [
    ("index.html", include_str!("../example/index.html")),
    ("style.css", include_str!("../example/style.css")),
    ("price.js", include_str!("../example/price.js")),
];

pub struct Computer {
    pub about: String,
    machine: Machine,
    /// Models that are already here.
    pub found: usize,
}

impl Computer {
    /// Whether `llama-server`, which runs the models, was found.
    pub fn runs(&self) -> bool {
        self.machine.server
    }
}

pub struct Setup {
    /// Whether the model is settled, and only the folder is missing.
    pub settled: bool,
    pub offers: Vec<&'static Suggestion>,
    pub chosen: usize,
    pub computer: Option<Computer>,
    coming: Receiver<Computer>,
    pub problem: String,
    /// When the demo began to pretend.
    pub sham: Option<Instant>,
}

impl Setup {
    /// Measures the computer and looks for models without making the window wait.
    pub fn new(models: Option<Arc<Models>>, data: &Path) -> Self {
        let (sender, coming) = mpsc::channel();
        let data = data.to_path_buf();
        thread::spawn(move || {
            let models = models.unwrap_or_else(|| Arc::new(Models::new(&Config::default(), &data)));
            let machine = models.machine().clone();
            let about = models::computer(&machine);
            let _ = sender.send(Computer { about, machine, found: models.find().len() });
        });
        let (offers, problem) = Default::default();
        Self { settled: false, offers, chosen: 0, computer: None, coming, problem, sham: None }
    }

    /// Returns whether there is something new to show.
    pub fn receive(&mut self) -> bool {
        let Ok(computer) = self.coming.try_recv() else { return false };
        self.offers = around(&computer.machine);
        self.computer = Some(computer);
        true
    }

    /// How much of the download of the demo is done.
    pub fn pretended(&self) -> Option<f32> {
        self.sham.map(|since| (since.elapsed().as_secs_f32() / SHAM.as_secs_f32()).min(1.0))
    }

    pub fn shown(&self, muted: Color, green: Color, red: Color) -> Vec<Offer> {
        let (Some(computer), Some(best)) = (&self.computer, self.offers.first()) else { return Vec::new() };
        let said = &words().first;
        let offer = |model: &&'static Suggestion| {
            let place = model.place(&computer.machine);
            let (tag, tag_color, about) = match () {
                () if model == best => (said.best, green, said.best_about),
                () if place == Place::TooBig => (said.too_big, red, ""),
                () if model.bytes < best.bytes => (said.lighter, muted, said.lighter_about),
                () => (said.heavier, muted, said.heavier_about),
            };
            let machine = &computer.machine;
            let card = machine.card.as_ref().filter(|_| place == Place::Card).map(|card| card.memory);
            let total = card.unwrap_or(machine.ram).max(1);
            // In the round gigabytes that the line above shows, so that the sum closes.
            let left =
                ((total as f64 / (1u64 << 30) as f64).round() as u64 * 1_000_000_000).saturating_sub(model.needs());
            Offer {
                name: model.name.into(),
                size: models::file_size(model.bytes).into(),
                tag: tag.into(),
                tag_color,
                about: about.into(),
                fits: place != Place::TooBig,
                part: model.needs() as f32 / total as f32,
                uses: (said.uses)(&models::file_size(model.needs())).into(),
                leaves: if left > 0 { (said.leaves)(&models::file_size(left)) } else { String::new() }.into(),
            }
        };
        self.offers.iter().map(offer).collect()
    }
}

/// The best model for this computer, then a lighter and a heavier one.
fn around(machine: &Machine) -> Vec<&'static Suggestion> {
    let best = recommend(machine);
    let place = SUGGESTIONS.iter().position(|model| model == best).unwrap_or(0);
    let others = [place.checked_sub(1), Some(place + 1), if place == 0 { Some(2) } else { None }];
    [best].into_iter().chain(others.into_iter().flatten().filter_map(|other| SUGGESTIONS.get(other))).collect()
}

fn home() -> PathBuf {
    env::home_dir().unwrap_or_default().join("Kern")
}

/// A new empty folder, with a number when the name is taken.
pub fn new_project() -> io::Result<PathBuf> {
    let (home, name) = (home(), words().first.folders[0]);
    let names = (1..).map(|n| if n == 1 { name.to_string() } else { format!("{name}-{n}") });
    let folder = names.map(|name| home.join(name)).find(|folder| !folder.exists()).unwrap_or(home);
    fs::create_dir_all(&folder)?;
    Ok(folder)
}

/// A small page to play with. What the person already changed in it stays.
pub fn example() -> io::Result<PathBuf> {
    let folder = home().join(words().first.folders[1]);
    write_example(&folder)?;
    Ok(folder)
}

fn write_example(folder: &Path) -> io::Result<()> {
    fs::create_dir_all(folder)?;
    for (name, text) in EXAMPLE {
        let file = folder.join(name);
        if !file.exists() {
            fs::write(file, text)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_best_model_comes_first_and_others_after() {
        let machine = |gigabytes: u64| Machine { ram: gigabytes << 30, card: None, server: true };
        let names = |gigabytes| around(&machine(gigabytes)).iter().map(|model| model.name).collect::<Vec<_>>();
        assert_eq!(names(8), ["Qwen3.5 4B", "Qwen3.5 2B", "Qwen3.5 9B"]);
        assert_eq!(names(4), ["Qwen3.5 2B", "Qwen3.5 4B", "Qwen3.5 9B"]);
    }

    #[test]
    fn the_example_keeps_what_the_person_changed() {
        let folder = env::temp_dir().join(format!("kern-example-{}", std::process::id()));
        write_example(&folder).unwrap();
        fs::write(folder.join("style.css"), "mine").unwrap();
        write_example(&folder).unwrap();
        assert_eq!(fs::read_to_string(folder.join("style.css")).unwrap(), "mine");
        assert!(folder.join("index.html").exists());
        fs::remove_dir_all(folder).unwrap();
    }
}

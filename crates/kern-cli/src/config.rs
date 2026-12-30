//! `config.toml` in the user's config folder. A missing file means the defaults.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use directories::ProjectDirs;
use kern_llm::{Dial, Thinking};
use kern_tools::{Sandbox, ServerConfig, sandbox_available};
use serde::de::Error;
use serde::{Deserialize, Deserializer};

use crate::language::t;
use crate::persona::Persona;

/// File with the level of thinking chosen in the menu.
const THINKING: &str = "thinking";
/// It exists when the limit of steps was turned off in the menu.
const NO_LIMIT: &str = "no-step-limit";
const INTERNET: &str = "internet";
const DEFAULT_URL: &str = "http://127.0.0.1:8080";

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub url: Option<String>,
    /// Output limit per reply, in tokens.
    pub max_output: Option<usize>,
    /// How much the model thinks: a level, or just on and off.
    pub thinking: Option<Level>,
    /// Off lets a request go on for as many steps as the model wants.
    pub step_limit: Option<bool>,
    /// Commands of the model have internet without asking.
    pub internet: Option<bool>,
    /// Seconds that a command of the model may take.
    pub command_timeout: Option<NonZeroU32>,
    /// Seconds that the tests and the build of the project may take.
    pub test_timeout: Option<NonZeroU32>,
    /// Gives the model a tool to write down the steps of a request.
    pub task_list: bool,
    /// Off leaves the mouse to the terminal, with its own way to select text.
    pub mouse: bool,
    /// Score from which a command runs without asking, up to 1000.
    pub score: Option<u16>,
    /// Off lets approved commands reach the whole computer.
    pub sandbox: bool,
    /// Other folders that commands may read inside the sandbox.
    pub sandbox_folders: Vec<PathBuf>,
    /// A SearXNG that answers the searches of the model, in place of DuckDuckGo.
    pub search: Option<String>,
    pub server: Server,
    /// Servers of tools, by name.
    pub mcp: BTreeMap<String, ServerConfig>,
}

#[derive(Clone, Copy, Debug)]
pub struct Level(pub Thinking);

impl<'de> Deserialize<'de> for Level {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Written {
            Switch(bool),
            Name(String),
        }
        Ok(Self(match Written::deserialize(from)? {
            Written::Switch(false) => Thinking::Off,
            Written::Switch(true) => Thinking::Medium,
            Written::Name(name) => Thinking::from_code(&name)
                .ok_or_else(|| D::Error::custom(format!("thinking = \"{name}\": off, low, medium or high")))?,
        }))
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            url: None,
            max_output: None,
            thinking: None,
            step_limit: None,
            internet: None,
            command_timeout: None,
            test_timeout: None,
            task_list: false,
            mouse: true,
            score: None,
            sandbox: true,
            sandbox_folders: Vec::new(),
            search: None,
            server: Server::default(),
            mcp: BTreeMap::new(),
        }
    }
}

/// How to start `llama-server`. What is not here, Kern decides by itself.
#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Server {
    pub model: Option<PathBuf>,
    pub binary: PathBuf,
    pub context: Option<usize>,
    pub args: Vec<String>,
}

impl Default for Server {
    fn default() -> Self {
        Self { model: None, binary: "llama-server".into(), context: None, args: Vec::new() }
    }
}

impl Config {
    pub fn load() -> Result<Self, String> {
        let path = file()?;
        match fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text).map_err(|error| format!("{}:\n{error}", path.display())),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(format!("{}: {error}", path.display())),
        }
    }

    /// What the agent needs to know, with what was chosen in the menu when the file says nothing.
    pub fn agent(&self, data: &Path) -> kern_core::Config {
        let mut settings = kern_core::Config::default();
        settings.max_output = self.max_output.unwrap_or(settings.max_output);
        let saved = || Thinking::from_code(&fs::read_to_string(data.join(THINKING)).ok()?);
        settings.thinking = Dial::new(self.thinking.map(|level| level.0).or_else(saved).unwrap_or_default());
        settings.limited.store(self.step_limit.unwrap_or(!data.join(NO_LIMIT).exists()), Ordering::Relaxed);
        settings.about = Arc::new(Persona::load(data).prompt().into());
        settings
    }

    /// For commands, and for tests and builds.
    pub fn timeouts(&self) -> [Option<Duration>; 2] {
        [self.command_timeout, self.test_timeout].map(|time| Some(Duration::from_secs(time?.get().into())))
    }

    pub fn internet(&self, data: &Path) -> Arc<AtomicBool> {
        Arc::new(self.internet.unwrap_or(data.join(INTERNET).exists()).into())
    }

    /// With a Qwen3.5 of 4B, no risky command of `bench/judge.py` went over 728.
    pub fn cut(&self) -> u16 {
        self.score.unwrap_or(850)
    }

    /// Where approved commands run. `None` when it is off or the system has no way.
    pub fn sandbox(&self, data: &Path) -> Result<Option<Sandbox>, String> {
        if !self.sandbox {
            return Ok(None);
        }
        Sandbox::open(data, &self.sandbox_folders).map_err(|error| format!("sandbox: {error}"))
    }

    pub fn sandbox_state(&self) -> &'static str {
        match () {
            () if !self.sandbox => t().sandbox_off,
            () if sandbox_available() => t().sandbox_on,
            () if cfg!(target_os = "linux") => t().sandbox_missing,
            () => t().sandbox_none,
        }
    }

    pub fn url(&self) -> &str {
        self.url.as_deref().unwrap_or(DEFAULT_URL)
    }
}

pub fn save_thinking(data: &Path, level: Thinking) -> std::io::Result<()> {
    fs::write(data.join(THINKING), level.code())
}

pub fn save_step_limit(data: &Path, on: bool) -> std::io::Result<()> {
    mark(&data.join(NO_LIMIT), !on)
}

pub fn save_internet(data: &Path, on: bool) -> std::io::Result<()> {
    mark(&data.join(INTERNET), on)
}

/// An empty file that says yes by being there.
fn mark(file: &Path, there: bool) -> std::io::Result<()> {
    match there {
        true => fs::write(file, ""),
        false if file.exists() => fs::remove_file(file),
        false => Ok(()),
    }
}

fn folders() -> Result<ProjectDirs, String> {
    ProjectDirs::from("", "", "kern").ok_or_else(|| t().no_home.into())
}

pub fn file() -> Result<PathBuf, String> {
    Ok(folders()?.config_dir().join("config.toml"))
}

/// Skills for every project.
pub fn skills_folder() -> Result<PathBuf, String> {
    Ok(folders()?.config_dir().join("skills"))
}

/// Requests saved for every project.
pub fn commands_folder() -> Result<PathBuf, String> {
    Ok(folders()?.config_dir().join("commands"))
}

/// Undo history and logs. Local on purpose: on Windows the roaming folder may be synchronised.
pub fn data_folder() -> Result<PathBuf, String> {
    Ok(folders()?.data_local_dir().to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_step_limit_is_remembered_but_the_file_wins() {
        let data = tempfile::tempdir().unwrap();
        let limited = |text: &str| {
            let config = toml::from_str::<Config>(text).unwrap();
            config.agent(data.path()).limited.load(Ordering::Relaxed)
        };
        assert!(limited("") && !limited("step_limit = false"));
        save_step_limit(data.path(), false).unwrap();
        assert!(!limited("") && limited("step_limit = true"));
        save_step_limit(data.path(), true).unwrap();
        assert!(limited(""));
        let internet = |config: Config| config.internet(data.path()).load(Ordering::Relaxed);
        assert!(!internet(Config::default()));
        save_internet(data.path(), true).unwrap();
        assert!(internet(Config::default()) && !internet(Config { internet: Some(false), ..Config::default() }));
    }

    #[test]
    fn thinking_is_a_level_or_a_switch() {
        let level = |text: &str| toml::from_str::<Config>(text).map(|config| config.thinking.map(|level| level.0));
        assert_eq!(level("").unwrap(), None);
        assert_eq!(level("thinking = false").unwrap(), Some(Thinking::Off));
        assert_eq!(level("thinking = \"low\"").unwrap(), Some(Thinking::Low));
        assert!(level("thinking = \"muito\"").unwrap_err().to_string().contains("off, low, medium or high"));
    }
}

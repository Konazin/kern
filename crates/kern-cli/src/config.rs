//! `config.toml` in the user's config folder. A missing file means the defaults.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use directories::ProjectDirs;
use kern_tools::{Sandbox, ServerConfig, sandbox_available};
use serde::Deserialize;

use crate::language::t;

const DEFAULT_URL: &str = "http://127.0.0.1:8080";

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub url: Option<String>,
    /// Output limit per reply, in tokens.
    pub max_output: Option<usize>,
    pub thinking: Option<bool>,
    /// Off leaves the mouse to the terminal, which then selects text without Shift.
    pub mouse: bool,
    /// Score from which a command runs without asking, up to 1000.
    pub score: Option<u16>,
    /// Off lets approved commands reach the whole computer.
    pub sandbox: bool,
    /// Other folders that commands may read inside the sandbox.
    pub sandbox_folders: Vec<PathBuf>,
    pub server: Server,
    /// Servers of tools, by name.
    pub mcp: BTreeMap<String, ServerConfig>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            url: None,
            max_output: None,
            thinking: None,
            mouse: true,
            score: None,
            sandbox: true,
            sandbox_folders: Vec::new(),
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

/// Undo history and logs. Local on purpose: on Windows the roaming folder may be synchronised.
pub fn data_folder() -> Result<PathBuf, String> {
    Ok(folders()?.data_local_dir().to_path_buf())
}

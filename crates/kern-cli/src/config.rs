//! `config.toml` in the user's config folder. A missing file means the defaults.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use directories::ProjectDirs;
use kern_llm::ServerOptions;
use serde::Deserialize;

use crate::language::t;

const DEFAULT_URL: &str = "http://127.0.0.1:8080";

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub url: Option<String>,
    /// Output limit per reply, in tokens.
    pub max_output: Option<usize>,
    pub thinking: Option<bool>,
    /// Off leaves the mouse to the terminal, which then selects text without Shift.
    pub mouse: bool,
    pub server: Server,
}

impl Default for Config {
    fn default() -> Self {
        Self { url: None, max_output: None, thinking: None, mouse: true, server: Server::default() }
    }
}

/// With a model set, Kern starts and stops `llama-server` by itself.
#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Server {
    pub model: Option<PathBuf>,
    pub binary: PathBuf,
    pub context: usize,
    pub args: Vec<String>,
}

impl Default for Server {
    fn default() -> Self {
        Self { model: None, binary: "llama-server".into(), context: 8192, args: Vec::new() }
    }
}

impl Server {
    /// How to start the server, or `None` when the person starts it.
    pub fn options(&self, data: &Path) -> Option<ServerOptions> {
        Some(ServerOptions {
            binary: self.binary.clone(),
            model: self.model.clone()?,
            context: self.context,
            args: self.args.clone(),
            log: data.join("llama-server.log"),
        })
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

/// Undo history and logs. Local on purpose: on Windows the roaming folder may be synchronised.
pub fn data_folder() -> Result<PathBuf, String> {
    Ok(folders()?.data_local_dir().to_path_buf())
}

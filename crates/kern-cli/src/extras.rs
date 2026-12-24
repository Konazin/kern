//! Skills and MCP servers: where they come from, and which ones the person turned off.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::{fs, io};

use kern_tools::{ExternalTool, Extra, Extras, Sources};

use crate::config::{self, Config};

pub struct Catalog {
    sources: Sources,
    data: PathBuf,
    /// Tools that are not of a server, as in the demo.
    own: Vec<Arc<dyn ExternalTool>>,
    /// What is off, by `key`.
    off: Mutex<BTreeSet<String>>,
}

impl Catalog {
    pub fn new(config: &Config, data: &Path, own: Vec<Arc<dyn ExternalTool>>) -> Self {
        // The second one is shared by every agent that follows the standard.
        let skills = [config::skills_folder().ok(), std::env::home_dir().map(|home| home.join(".agents/skills"))];
        let sources = Sources {
            skills: skills.into_iter().flatten().collect(),
            servers: config.mcp.iter().map(|(name, server)| (name.clone(), server.clone())).collect(),
        };
        let off = fs::read_to_string(file(data)).unwrap_or_default().lines().map(String::from).collect();
        Self { sources, data: data.into(), own, off: Mutex::new(off) }
    }

    /// Those that are on, ready for the agent of one project.
    pub fn open(&self, project: &Path) -> Extras {
        let mut extras = self.sources.open(project, &self.data, &|extra| self.is_on(extra));
        self.own.iter().for_each(|tool| extras.add(tool.clone()));
        extras
    }

    pub fn list(&self, project: &Path) -> Vec<Extra> {
        self.sources.list(project, &self.data)
    }

    pub fn is_on(&self, extra: &Extra) -> bool {
        !self.off.lock().unwrap().contains(&key(extra))
    }

    /// Turns one on or off, from now on.
    pub fn toggle(&self, extra: &Extra) -> io::Result<()> {
        let mut off = self.off.lock().unwrap();
        let key = key(extra);
        if !off.remove(&key) {
            off.insert(key);
        }
        fs::write(file(&self.data), off.iter().map(|key| format!("{key}\n")).collect::<String>())
    }
}

fn file(data: &Path) -> PathBuf {
    data.join("extras-off")
}

fn key(extra: &Extra) -> String {
    match extra {
        Extra::Skill { name, .. } => format!("skill:{name}"),
        Extra::Server { name, .. } => format!("mcp:{name}"),
    }
}

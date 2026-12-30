//! Skills and MCP servers: where they come from, and which ones the person turned on or off.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::{fs, io};

use kern_tools::{ExternalTool, Extra, Extras, Sources};

use crate::config::{self, Config};
use crate::web;

pub struct Catalog {
    sources: Sources,
    data: PathBuf,
    /// Tools that are not of a server, as in the demo.
    own: Vec<Arc<dyn ExternalTool>>,
    /// The SearXNG of the person, if there is one.
    search: Option<String>,
    /// What the person changed from how it starts, by `key`.
    changed: Mutex<BTreeSet<String>>,
}

impl Catalog {
    pub fn new(config: &Config, data: &Path, own: Vec<Arc<dyn ExternalTool>>) -> Self {
        let sources = Sources {
            skills: config::skills_folder().into_iter().collect(),
            shared: std::env::home_dir().map(|home| home.join(".agents/skills")).into_iter().collect(),
            servers: config.mcp.iter().map(|(name, server)| (name.clone(), server.clone())).collect(),
        };
        let changed = fs::read_to_string(file(data)).unwrap_or_default().lines().map(String::from).collect();
        Self { sources, data: data.into(), own, search: config.search.clone(), changed: Mutex::new(changed) }
    }

    /// Those that are on, ready for the agent of one project.
    pub fn open(&self, project: &Path) -> Extras {
        let mut extras = self.sources.open(project, &self.data, &|extra| self.is_on(extra));
        self.own.iter().for_each(|tool| extras.add(tool.clone()));
        if self.is_on(&Extra::Web) {
            web::tools(self.search.as_deref()).into_iter().for_each(|tool| extras.add(tool));
        }
        extras
    }

    pub fn list(&self, project: &Path) -> Vec<Extra> {
        let mut list = self.sources.list(project, &self.data);
        list.insert(0, Extra::Web);
        list
    }

    pub fn is_on(&self, extra: &Extra) -> bool {
        // Installing a skill for other agents does not mean spending a small model's prompt on it.
        // The web sends words of the conversation to other people's computers, so it waits for the person too.
        let starts_on = !matches!(extra, Extra::Skill { shared: true, .. } | Extra::Web);
        starts_on != self.changed.lock().unwrap().contains(&key(extra))
    }

    /// Turns one on or off, from now on.
    pub fn toggle(&self, extra: &Extra) -> io::Result<()> {
        let mut changed = self.changed.lock().unwrap();
        let key = key(extra);
        if !changed.remove(&key) {
            changed.insert(key);
        }
        fs::write(file(&self.data), changed.iter().map(|key| format!("{key}\n")).collect::<String>())
    }
}

fn file(data: &Path) -> PathBuf {
    data.join("extras")
}

fn key(extra: &Extra) -> String {
    match extra {
        Extra::Skill { name, shared: true, .. } => format!("shared-skill:{name}"),
        Extra::Skill { name, .. } => format!("skill:{name}"),
        Extra::Server { name, .. } => format!("mcp:{name}"),
        Extra::Web => "web".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_lasts_and_shared_skills_wait_for_one() {
        let data = tempfile::tempdir().unwrap();
        let open = || Catalog::new(&Config::default(), data.path(), Vec::new());
        let skill = |shared| Extra::Skill { name: "pdf".into(), description: String::new(), shared };
        assert_eq!((open().is_on(&skill(false)), open().is_on(&skill(true))), (true, false));
        open().toggle(&skill(true)).unwrap();
        assert_eq!((open().is_on(&skill(false)), open().is_on(&skill(true))), (true, true));
        open().toggle(&skill(true)).unwrap();
        assert!(!open().is_on(&skill(true)));

        let project = tempfile::tempdir().unwrap();
        let has = || open().open(project.path()).find("web_search", true).is_some();
        assert!(!has());
        open().toggle(&Extra::Web).unwrap();
        assert!(has());
    }
}

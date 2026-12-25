//! The projects and conversations of the side bar. Their order never changes while the window is open.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::thread;

use kern_cli::projects;
use kern_cli::sessions::Store;
use kern_cli::tui::app::{App, Block};
use kern_cli::tui::star::Stage;
use kern_tools::{Workspace, repository_state};

const PINS: &str = "pinned";
/// Conversations shown of each project.
const CHATS: usize = 12;
const PROJECTS: usize = 15;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chat {
    /// `None` until the first answer, when it is saved.
    pub id: Option<u64>,
    pub title: String,
}

pub struct Project {
    pub path: PathBuf,
    pub name: String,
    pub open: bool,
    pub stage: Stage,
    pub chats: Vec<Chat>,
}

/// What a row does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    Title,
    Project(usize),
    Chat { project: usize, id: Option<u64>, pinned: bool },
    Empty,
}

pub struct Side {
    data: PathBuf,
    pub projects: Vec<Project>,
    pins: Vec<(u64, PathBuf)>,
    stages: Receiver<(PathBuf, Stage)>,
}

impl Side {
    /// `around` also shows the projects next to the current one, even if never used.
    pub fn new(data: &Path, current: &Path, around: bool) -> Self {
        let mut paths = if around { projects::suggestions(data, current) } else { projects::remembered(data) };
        paths.retain(|path| path != current && path.is_dir());
        paths.insert(0, current.into());
        paths.truncate(PROJECTS);
        let pins = fs::read_to_string(data.join(PINS)).unwrap_or_default();
        let pin = |line: &str| line.split_once('\t').and_then(|(id, path)| Some((id.parse().ok()?, path.into())));
        let (sender, stages) = mpsc::channel();
        let side = Self {
            data: data.into(),
            projects: paths.iter().map(|path| read(data, path)).collect(),
            pins: pins.lines().filter_map(pin).collect(),
            stages,
        };
        // Git may take a while, and nobody waits for it to see the window.
        thread::spawn(move || {
            for path in paths {
                let state = Workspace::new(&path).ok().and_then(|workspace| repository_state(&workspace).ok());
                if let Some(state) = state
                    && sender.send((path, Stage::of(state.as_ref()))).is_err()
                {
                    return;
                }
            }
        });
        side
    }

    /// Reads the conversations of a project again.
    pub fn read(&mut self, project: usize) {
        let project = &mut self.projects[project];
        project.chats = read(&self.data, &project.path).chats;
    }

    pub fn position(&self, path: &Path) -> Option<usize> {
        self.projects.iter().position(|project| project.path == path)
    }

    /// Puts what the open tabs know in the list.
    pub fn update<'a>(&mut self, apps: impl Iterator<Item = &'a App>) {
        while let Ok((path, stage)) = self.stages.try_recv() {
            if let Some(index) = self.position(&path) {
                self.projects[index].stage = stage;
            }
        }
        for app in apps {
            let index = self.position(app.root()).unwrap_or_else(|| {
                self.projects.insert(0, read(&self.data, app.root()));
                0
            });
            let project = &mut self.projects[index];
            if let Some(state) = &app.git {
                project.stage = Stage::of(state.as_ref());
            }
            project.chats = chats(app.sessions.iter().map(|session| (session.id, session.title.as_str())));
            let saved = app.conversation().is_some_and(|id| project.chats.iter().any(|chat| chat.id == Some(id)));
            if let Some(Block::User(text)) = app.entries.first().map(|entry| &entry.block)
                && !saved
            {
                let title = text.lines().next().unwrap_or_default().into();
                project.chats.insert(0, Chat { id: None, title });
            }
        }
    }

    pub fn toggle_pin(&mut self, project: usize, id: u64) -> std::io::Result<()> {
        let pin = (id, self.projects[project].path.clone());
        match self.pins.iter().position(|other| *other == pin) {
            Some(index) => drop(self.pins.remove(index)),
            None => self.pins.push(pin),
        }
        let text: String = self.pins.iter().map(|(id, path)| format!("{id}\t{}\n", path.display())).collect();
        fs::write(self.data.join(PINS), text)
    }

    pub fn is_pinned(&self, project: usize, id: Option<u64>) -> bool {
        self.pins.iter().any(|(pin, path)| Some(*pin) == id && *path == self.projects[project].path)
    }

    pub fn pinned(&self) -> impl Iterator<Item = (usize, &Chat)> {
        self.pins.iter().filter_map(|(id, path)| {
            let project = self.position(path)?;
            Some((project, self.projects[project].chats.iter().find(|chat| chat.id == Some(*id))?))
        })
    }
}

fn chats<'a>(sessions: impl Iterator<Item = (u64, &'a str)>) -> Vec<Chat> {
    let mut chats: Vec<_> = sessions.map(|(id, title)| Chat { id: Some(id), title: title.into() }).collect();
    // By when it began, so that answering an old one does not make the list jump.
    chats.sort_by_key(|chat| std::cmp::Reverse(chat.id));
    chats.truncate(CHATS);
    chats
}

fn read(data: &Path, path: &Path) -> Project {
    let sessions = Workspace::new(path).map(|workspace| Store::open(data, &workspace).list()).unwrap_or_default();
    Project {
        path: path.into(),
        name: projects::name(path),
        open: false,
        stage: Stage::Void,
        chats: chats(sessions.iter().map(|session| (session.id, session.title.as_str()))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pin_survives_closing_the_window() {
        let folder = std::env::temp_dir().join(format!("kern-pins-{}", std::process::id()));
        let project = folder.join("loja");
        fs::create_dir_all(&project).unwrap();
        let project = project.canonicalize().unwrap();
        let mut side = Side::new(&folder, &project, false);
        side.toggle_pin(0, 7).unwrap();
        assert!(Side::new(&folder, &project, false).is_pinned(0, Some(7)));
        side.toggle_pin(0, 7).unwrap();
        assert!(!Side::new(&folder, &project, false).is_pinned(0, Some(7)));
        fs::remove_dir_all(folder).unwrap();
    }
}

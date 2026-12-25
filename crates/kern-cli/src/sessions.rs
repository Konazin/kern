//! Saved conversations, one file each, separated by project.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use kern_core::Exchange;
use kern_tools::Workspace;
use serde::{Deserialize, Serialize};

use crate::language::t;

const KEPT: usize = 100;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Session {
    /// Milliseconds since 1970 when it started. Also the file name.
    pub id: u64,
    /// Milliseconds since 1970 of the latest answer.
    pub updated: u64,
    pub title: String,
    pub turns: Vec<Exchange>,
    /// When each of them was asked. Old conversations do not have it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asked: Vec<u64>,
}

impl Session {
    pub fn new(first_request: &str) -> Self {
        let line = first_request.lines().find(|line| !line.trim().is_empty()).unwrap_or_default().trim();
        let mut title: String = line.chars().take(48).collect();
        if title.len() < line.len() {
            title.push('…');
        }
        Self { id: now(), updated: now(), title, turns: Vec::new(), asked: Vec::new() }
    }
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_millis() as u64)
}

/// "now", "5 min ago", "yesterday".
pub fn age(time: u64) -> String {
    let minutes = (now().saturating_sub(time) / 60_000) as usize;
    match (minutes, minutes / 60, minutes / 1440) {
        (0, ..) => t().now.into(),
        (minutes, 0, _) => (t().minutes_ago)(minutes),
        (_, hours, 0) => (t().hours_ago)(hours),
        (.., 1) => t().yesterday.into(),
        (.., days) => (t().days_ago)(days),
    }
}

pub struct Store {
    folder: PathBuf,
}

impl Store {
    pub fn open(data: &Path, workspace: &Workspace) -> Self {
        Self { folder: data.join("sessions").join(workspace.id()) }
    }

    /// Newest first. A damaged file only loses its own conversation.
    pub fn list(&self) -> Vec<Session> {
        let files = fs::read_dir(&self.folder).into_iter().flatten().flatten();
        let mut sessions: Vec<Session> =
            files.filter_map(|file| serde_json::from_slice(&fs::read(file.path()).ok()?).ok()).collect();
        sessions.sort_by_key(|session| std::cmp::Reverse(session.updated));
        sessions
    }

    pub fn save(&self, session: &Session) -> io::Result<()> {
        fs::create_dir_all(&self.folder)?;
        // Conversations can hold private code; temporary files are created readable by the owner only.
        let mut file = tempfile::NamedTempFile::new_in(&self.folder)?;
        file.write_all(&serde_json::to_vec(session)?)?;
        file.persist(self.path(session.id)).map_err(|error| error.error)?;
        for old in self.list().iter().skip(KEPT) {
            let _ = fs::remove_file(self.path(old.id));
        }
        Ok(())
    }

    pub fn rename(&self, id: u64, title: &str) -> io::Result<()> {
        let mut session: Session = serde_json::from_slice(&fs::read(self.path(id))?)?;
        session.title = title.into();
        self.save(&session)
    }

    pub fn delete(&self, id: u64) -> io::Result<()> {
        fs::remove_file(self.path(id))
    }

    fn path(&self, id: u64) -> PathBuf {
        self.folder.join(format!("{id}.json"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversations_come_back_newest_first_and_apart_by_project() {
        let data = tempfile::tempdir().unwrap();
        let (shop, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let open = |project: &tempfile::TempDir| Store::open(data.path(), &Workspace::new(project.path()).unwrap());
        let store = open(&shop);
        let session =
            |id, updated| Session { id, updated, turns: vec![Exchange::new("oi", "olá")], ..Session::new("oi") };
        store.save(&session(1, 50)).unwrap();
        store.save(&session(2, 40)).unwrap();
        fs::write(store.folder.join("3.json"), "{quebrado").unwrap();
        assert_eq!(store.list().iter().map(|s| s.id).collect::<Vec<_>>(), [1, 2]);
        assert!(open(&other).list().is_empty());
    }

    #[test]
    fn titles_come_from_the_first_line() {
        assert_eq!(Session::new("\n  Corrige isso\nmais").title, "Corrige isso");
        assert!(Session::new(&"x".repeat(80)).title.ends_with('…'));
    }
}

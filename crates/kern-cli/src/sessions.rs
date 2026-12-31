//! Saved conversations, one file each, separated by project.

use std::ffi::OsStr;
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
        let mut sessions: Vec<Session> = files
            .filter_map(|file| {
                // Only canonical entries count; a temp file left by an interrupted save is not one.
                let id = canonical_id(&file.file_name())?;
                let session: Session = serde_json::from_slice(&fs::read(file.path()).ok()?).ok()?;
                (session.id == id).then_some(session)
            })
            .collect();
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

/// Canonical session file name, as [`Store::path`] produces it: decimal digits without a leading zero.
fn canonical_id(name: &OsStr) -> Option<u64> {
    let stem = name.to_str()?.strip_suffix(".json")?;
    if stem.is_empty()
        || !stem.bytes().all(|byte| byte.is_ascii_digit())
        || (stem.len() > 1 && stem.as_bytes()[0] == b'0')
    {
        return None;
    }
    stem.parse().ok()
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
    fn an_unpublished_temp_file_is_not_a_session() {
        let data = tempfile::tempdir().unwrap();
        let shop = tempfile::tempdir().unwrap();
        let store = Store::open(data.path(), &Workspace::new(shop.path()).unwrap());
        let session =
            |id, updated| Session { id, updated, turns: vec![Exchange::new("oi", "olá")], ..Session::new("oi") };
        store.save(&session(1, 50)).unwrap();
        store.save(&session(2, 40)).unwrap();
        // A concurrent save died after writing a complete file but before persisting it.
        let mut stray = tempfile::NamedTempFile::new_in(&store.folder).unwrap();
        serde_json::to_writer(&mut stray, &session(3, 60)).unwrap();
        assert_eq!(store.list().iter().map(|s| s.id).collect::<Vec<_>>(), [1, 2]);
        // A real persist still shows up.
        store.save(&session(3, 70)).unwrap();
        assert_eq!(store.list().iter().map(|s| s.id).collect::<Vec<_>>(), [3, 1, 2]);
    }

    #[test]
    fn a_file_whose_name_disagrees_with_its_id_is_not_listed() {
        let data = tempfile::tempdir().unwrap();
        let shop = tempfile::tempdir().unwrap();
        let store = Store::open(data.path(), &Workspace::new(shop.path()).unwrap());
        let session =
            |id, updated| Session { id, updated, turns: vec![Exchange::new("oi", "olá")], ..Session::new("oi") };
        store.save(&session(1, 50)).unwrap();
        // Canonical names are produced by Store::path; this one lies about its id.
        fs::write(store.folder.join("4.json"), serde_json::to_vec(&session(5, 60)).unwrap()).unwrap();
        assert_eq!(store.list().iter().map(|s| s.id).collect::<Vec<_>>(), [1]);
    }

    #[test]
    fn a_stray_temp_file_does_not_count_toward_the_retention_limit() {
        let data = tempfile::tempdir().unwrap();
        let shop = tempfile::tempdir().unwrap();
        let store = Store::open(data.path(), &Workspace::new(shop.path()).unwrap());
        fs::create_dir_all(&store.folder).unwrap();
        // Fill the folder with KEPT - 1 published sessions written straight to their canonical
        // paths, so the test does not go through save() and evict on every write.
        for id in 1..KEPT as u64 {
            let session = Session { id, updated: id, ..Session::new("oi") };
            fs::write(store.path(id), serde_json::to_vec(&session).unwrap()).unwrap();
        }
        // A temp file left behind by an interrupted save holds a complete session with a newer
        // timestamp than anything published. It must not count toward KEPT nor be evicted first.
        let mut stray = tempfile::NamedTempFile::new_in(&store.folder).unwrap();
        serde_json::to_writer(&mut stray, &Session { id: 1_000, updated: 50_000, ..Session::new("oi") }).unwrap();
        // The last real save lands on top; nothing may be pushed out of the limit.
        store.save(&Session { id: KEPT as u64, updated: 60_000, ..Session::new("oi") }).unwrap();
        let listed: Vec<u64> = store.list().iter().map(|s| s.id).collect();
        // KEPT - 1 written directly plus the one just saved; the stray temp file is not one of them.
        assert_eq!(listed.len(), KEPT);
        assert_eq!(listed[0], KEPT as u64);
        assert_eq!(&listed[1..], &(1..KEPT as u64).rev().collect::<Vec<_>>()[..]);
        // Every published session, the oldest first of all, is still on disk.
        for id in 1..=KEPT as u64 {
            assert!(store.path(id).exists(), "session {id} was evicted");
        }
    }

    #[test]
    fn only_canonical_decimal_names_are_session_ids() {
        let id = |name: &str| Path::new(name).file_name().and_then(canonical_id);
        assert_eq!(id("0.json"), Some(0));
        assert_eq!(id("18446744073709551615.json"), Some(u64::MAX));
        // Leading zero, sign, wrong case, wrong suffix, empty stem and overflow are not canonical.
        assert_eq!(id("01.json"), None);
        assert_eq!(id("+1.json"), None);
        assert_eq!(id("1.JSON"), None);
        assert_eq!(id("1.txt"), None);
        assert_eq!(id(".json"), None);
        assert_eq!(id("18446744073709551616.json"), None);
    }

    #[test]
    fn titles_come_from_the_first_line() {
        assert_eq!(Session::new("\n  Corrige isso\nmais").title, "Corrige isso");
        assert!(Session::new(&"x".repeat(80)).title.ends_with('…'));
    }
}

//! Remembers what each request changed, so it can be undone even after Kern closes.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::files::write_atomic;
use crate::workspace::Workspace;

const KEPT: usize = 60;
/// Holds the moment of the latest request that was thrown away.
const LOST: &str = "lost";

/// The conversation that made a request, and when, both in milliseconds since 1970.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Moment {
    pub conversation: u64,
    pub time: u64,
}

/// One request and the files it changed, stored as `<n>/index.json` plus the original files.
#[derive(Debug, Serialize, Deserialize)]
struct Record {
    label: String,
    #[serde(default)]
    moment: Moment,
    files: Vec<Entry>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Entry {
    path: String,
    /// File that keeps the original content; `None` when the agent created the file.
    original: Option<String>,
    /// Fingerprint of what the agent wrote, to notice later edits by the person.
    written: String,
}

pub struct Journal {
    folder: PathBuf,
    current: Option<(PathBuf, Record)>,
    label: String,
    moment: Moment,
}

#[derive(Debug, PartialEq, Eq)]
pub struct UndoReport {
    pub label: String,
    pub restored: Vec<String>,
    pub deleted: Vec<String>,
}

impl Journal {
    /// `data` is Kern's own data folder. Projects get separate folders inside it.
    pub fn open(data: &Path, workspace: &Workspace) -> Self {
        Self {
            folder: data.join("undo").join(workspace.id()),
            current: None,
            label: String::new(),
            moment: Moment::default(),
        }
    }

    pub fn begin(&mut self, label: &str) {
        self.current = None;
        self.label = label.chars().take(120).collect();
    }

    /// Says which conversation the next requests belong to.
    pub fn set_moment(&mut self, moment: Moment) {
        self.moment = moment;
    }

    /// Must be called before the file changes: without a saved original the edit must not happen.
    pub fn record(&mut self, path: &str, before: Option<&[u8]>, after: &[u8]) -> io::Result<()> {
        if self.current.is_none() {
            let number = self.numbers().last().map_or(1, |n| n + 1);
            let folder = self.folder.join(number.to_string());
            fs::create_dir_all(&folder)?;
            private(&self.folder)?;
            self.current = Some((folder, Record { label: self.label.clone(), moment: self.moment, files: Vec::new() }));
            self.prune();
        }
        let (folder, record) = self.current.as_mut().unwrap();
        let written = fingerprint(after);
        if let Some(entry) = record.files.iter_mut().find(|entry| entry.path == path) {
            entry.written = written; // the first original is the one worth keeping
        } else {
            let original = before.map(|_| record.files.len().to_string());
            if let (Some(name), Some(content)) = (&original, before) {
                fs::write(folder.join(name), content)?;
            }
            record.files.push(Entry { path: path.into(), original, written });
        }
        write_atomic(&folder.join("index.json"), Some(&serde_json::to_vec(record)?))
    }

    /// Puts back every file of the latest request. Changes nothing if any of them was edited since.
    pub fn undo(&mut self, workspace: &Workspace) -> Result<Option<UndoReport>, String> {
        let Some(number) = self.numbers().last().copied() else { return Ok(None) };
        let record = self.read(number)?;
        self.put_back(workspace, vec![(number, record)]).map(Some)
    }

    /// Puts back what a conversation changed from a moment on. All of it, or nothing.
    pub fn undo_since(&mut self, workspace: &Workspace, since: Moment) -> Result<Option<UndoReport>, String> {
        let records = self.since(since)?;
        if records.is_empty() {
            return Ok(None);
        }
        self.put_back(workspace, records).map(Some)
    }

    /// The files that `undo_since` would put back.
    pub fn changed_since(&self, since: Moment) -> Result<Vec<String>, String> {
        let records = self.since(since)?;
        let mut files: Vec<String> = Vec::new();
        for entry in records.into_iter().rev().flat_map(|(_, record)| record.files) {
            if !files.contains(&entry.path) {
                files.push(entry.path);
            }
        }
        Ok(files)
    }

    /// The latest comes first.
    fn since(&self, since: Moment) -> Result<Vec<(u64, Record)>, String> {
        let lost = fs::read_to_string(self.folder.join(LOST)).ok().and_then(|time| time.trim().parse::<u64>().ok());
        if lost.is_some_and(|lost| lost >= since.time) {
            return Err(format!("only the latest {KEPT} tasks that changed files can be undone"));
        }
        let mut records = Vec::new();
        for number in self.numbers().into_iter().rev() {
            let record = self.read(number)?;
            if record.moment.conversation == since.conversation && record.moment.time >= since.time {
                records.push((number, record));
            }
        }
        Ok(records)
    }

    fn read(&self, number: u64) -> Result<Record, String> {
        let index = fs::read(self.folder.join(number.to_string()).join("index.json"));
        serde_json::from_slice(&index.map_err(|error| error.to_string())?)
            .map_err(|error| format!("the undo record is damaged: {error}"))
    }

    /// `records` go from the latest to the oldest.
    fn put_back(&mut self, workspace: &Workspace, records: Vec<(u64, Record)>) -> Result<UndoReport, String> {
        let text = |error: io::Error| error.to_string();
        // What each file will hold, in the order in which they were found.
        let mut order: Vec<(PathBuf, String)> = Vec::new();
        let mut after: HashMap<PathBuf, Option<Vec<u8>>> = HashMap::new();
        let mut edited = Vec::new();
        for (number, record) in &records {
            let folder = self.folder.join(number.to_string());
            for entry in &record.files {
                let path = workspace.writable(&entry.path)?;
                let original =
                    entry.original.as_ref().map(|name| fs::read(folder.join(name))).transpose().map_err(text)?;
                let current = after.get(&path).cloned().unwrap_or_else(|| fs::read(&path).ok());
                if current == original {
                    continue; // already back to the original, or the write never finished
                }
                if current.is_none_or(|content| fingerprint(&content) != entry.written) {
                    edited.push(entry.path.clone());
                }
                if after.insert(path.clone(), original).is_none() {
                    order.push((path, entry.path.clone()));
                }
            }
        }
        if !edited.is_empty() {
            return Err(format!("these files changed after Kern edited them: {}", edited.join(", ")));
        }
        let label = records.last().map(|(_, record)| record.label.clone()).unwrap_or_default();
        let mut report = UndoReport { label, restored: Vec::new(), deleted: Vec::new() };
        for (path, name) in order {
            let original = after.remove(&path).flatten();
            write_atomic(&path, original.as_deref()).map_err(|error| format!("{name}: {error}"))?;
            if original.is_some() { &mut report.restored } else { &mut report.deleted }.push(name);
        }
        self.current = None;
        for (number, _) in &records {
            fs::remove_dir_all(self.folder.join(number.to_string())).map_err(text)?;
        }
        Ok(report)
    }

    fn numbers(&self) -> Vec<u64> {
        let entries = fs::read_dir(&self.folder).into_iter().flatten().flatten();
        let mut numbers: Vec<u64> = entries.filter_map(|e| e.file_name().to_str()?.parse().ok()).collect();
        numbers.sort_unstable();
        numbers
    }

    fn prune(&self) {
        let numbers = self.numbers();
        for number in &numbers[..numbers.len().saturating_sub(KEPT)] {
            let time = self.read(*number).map_or(0, |record| record.moment.time);
            let _ = fs::write(self.folder.join(LOST), time.to_string());
            let _ = fs::remove_dir_all(self.folder.join(number.to_string()));
        }
    }
}

pub(crate) fn fingerprint(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Originals can hold secrets, so other users of the machine must not read them.
#[cfg(unix)]
fn private(folder: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(folder, fs::Permissions::from_mode(0o700))
}

#[cfg(windows)]
fn private(_folder: &Path) -> io::Result<()> {
    Ok(()) // the user's AppData folder is already private
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Project {
        _base: tempfile::TempDir,
        data: PathBuf,
        workspace: Workspace,
    }

    fn project() -> Project {
        let base = tempfile::tempdir().unwrap();
        fs::create_dir(base.path().join("app")).unwrap();
        let workspace = Workspace::new(&base.path().join("app")).unwrap();
        Project { data: base.path().join("data"), workspace, _base: base }
    }

    fn change(journal: &mut Journal, workspace: &Workspace, name: &str, after: &str) {
        let path = workspace.root().join(name);
        journal.record(name, fs::read(&path).ok().as_deref(), after.as_bytes()).unwrap();
        fs::write(path, after).unwrap();
    }

    #[test]
    fn undo_restores_the_first_original_after_a_restart() {
        let Project { data, workspace, _base } = project();
        let file = workspace.root().join("a.txt");
        fs::write(&file, "um").unwrap();
        let mut journal = Journal::open(&data, &workspace);
        journal.begin("troca");
        change(&mut journal, &workspace, "a.txt", "dois");
        change(&mut journal, &workspace, "a.txt", "três");
        change(&mut journal, &workspace, "novo.txt", "x");

        let report = Journal::open(&data, &workspace).undo(&workspace).unwrap().unwrap();
        assert_eq!(report.label, "troca");
        assert_eq!((report.restored, report.deleted), (vec!["a.txt".to_string()], vec!["novo.txt".to_string()]));
        assert_eq!(fs::read_to_string(file).unwrap(), "um");
        assert!(!workspace.root().join("novo.txt").exists());
        assert_eq!(Journal::open(&data, &workspace).undo(&workspace).unwrap(), None);
    }

    #[test]
    fn undo_never_overwrites_the_persons_own_edit() {
        let Project { data, workspace, _base } = project();
        let mut journal = Journal::open(&data, &workspace);
        journal.begin("x");
        change(&mut journal, &workspace, "a.txt", "kern");
        change(&mut journal, &workspace, "b.txt", "kern");
        fs::write(workspace.root().join("a.txt"), "pessoa").unwrap();
        assert!(journal.undo(&workspace).unwrap_err().contains("a.txt"));
        assert!(workspace.root().join("b.txt").exists(), "a refused undo must change nothing");
    }

    #[test]
    fn a_conversation_goes_back_without_touching_another() {
        let Project { data, workspace, _base } = project();
        let read = |name: &str| fs::read_to_string(workspace.root().join(name)).ok();
        fs::write(workspace.root().join("a.txt"), "0").unwrap();
        let mut journal = Journal::open(&data, &workspace);
        let mut request = |conversation: u64, time: u64, name: &str, text: &str| {
            journal.set_moment(Moment { conversation, time });
            journal.begin(text);
            change(&mut journal, &workspace, name, text);
        };
        request(1, 10, "a.txt", "1");
        request(1, 20, "a.txt", "2");
        request(2, 25, "other.txt", "x");
        request(1, 30, "a.txt", "3");
        request(1, 30, "b.txt", "3");

        let since = Moment { conversation: 1, time: 20 };
        assert_eq!(journal.changed_since(since).unwrap(), ["a.txt", "b.txt"]);
        let report = journal.undo_since(&workspace, since).unwrap().unwrap();
        assert_eq!((report.restored, report.deleted), (vec!["a.txt".to_string()], vec!["b.txt".to_string()]));
        assert_eq!((read("a.txt"), read("b.txt"), read("other.txt")), (Some("1".into()), None, Some("x".into())));
        assert_eq!(journal.undo_since(&workspace, since).unwrap(), None);
    }

    #[test]
    fn going_back_never_loses_an_edit_made_between_two_requests() {
        let Project { data, workspace, _base } = project();
        let mut journal = Journal::open(&data, &workspace);
        journal.set_moment(Moment { conversation: 1, time: 10 });
        journal.begin("1");
        change(&mut journal, &workspace, "a.txt", "kern");
        fs::write(workspace.root().join("a.txt"), "person").unwrap();
        journal.set_moment(Moment { conversation: 1, time: 20 });
        journal.begin("2");
        change(&mut journal, &workspace, "a.txt", "kern again");
        assert!(journal.undo_since(&workspace, Moment { conversation: 1, time: 10 }).unwrap_err().contains("a.txt"));
        assert_eq!(fs::read_to_string(workspace.root().join("a.txt")).unwrap(), "kern again");
    }

    #[test]
    fn what_is_too_old_to_undo_is_not_undone_by_half() {
        let Project { data, workspace, _base } = project();
        let mut journal = Journal::open(&data, &workspace);
        for time in 1..=KEPT as u64 + 2 {
            journal.set_moment(Moment { conversation: 1, time });
            journal.begin("x");
            change(&mut journal, &workspace, "a.txt", &time.to_string());
        }
        assert!(journal.undo_since(&workspace, Moment { conversation: 1, time: 1 }).is_err());
        assert!(journal.undo_since(&workspace, Moment { conversation: 1, time: 9 }).unwrap().is_some());
    }
}

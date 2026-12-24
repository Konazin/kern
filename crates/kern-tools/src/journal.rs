//! Remembers what each request changed, so it can be undone even after Kern closes.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::files::write_atomic;
use crate::workspace::Workspace;

const KEPT: usize = 30;

/// One request and the files it changed, stored as `<n>/index.json` plus the original files.
#[derive(Debug, Serialize, Deserialize)]
struct Record {
    label: String,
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
        Self { folder: data.join("undo").join(workspace.id()), current: None, label: String::new() }
    }

    pub fn begin(&mut self, label: &str) {
        self.current = None;
        self.label = label.chars().take(120).collect();
    }

    /// Must be called before the file changes: without a saved original the edit must not happen.
    pub fn record(&mut self, path: &str, before: Option<&[u8]>, after: &[u8]) -> io::Result<()> {
        if self.current.is_none() {
            let number = self.numbers().last().map_or(1, |n| n + 1);
            let folder = self.folder.join(number.to_string());
            fs::create_dir_all(&folder)?;
            private(&self.folder)?;
            self.current = Some((folder, Record { label: self.label.clone(), files: Vec::new() }));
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
        let folder = self.folder.join(number.to_string());
        let text = |error: io::Error| error.to_string();
        let record: Record = serde_json::from_slice(&fs::read(folder.join("index.json")).map_err(text)?)
            .map_err(|error| format!("the undo record is damaged: {error}"))?;

        let mut plan = Vec::new();
        let mut edited = Vec::new();
        for entry in &record.files {
            let path = workspace.writable(&entry.path)?;
            let original = entry.original.as_ref().map(|name| fs::read(folder.join(name))).transpose().map_err(text)?;
            let current = fs::read(&path).ok();
            if current.as_deref() == original.as_deref() {
                continue; // already back to the original, or the write never finished
            }
            if current.is_none_or(|content| fingerprint(&content) != entry.written) {
                edited.push(entry.path.clone());
            }
            plan.push((path, entry.path.clone(), original));
        }
        if !edited.is_empty() {
            return Err(format!("these files changed after Kern edited them: {}", edited.join(", ")));
        }
        let mut report = UndoReport { label: record.label, restored: Vec::new(), deleted: Vec::new() };
        for (path, name, original) in plan {
            write_atomic(&path, original.as_deref()).map_err(|error| format!("{name}: {error}"))?;
            if original.is_some() { &mut report.restored } else { &mut report.deleted }.push(name);
        }
        self.current = None;
        fs::remove_dir_all(folder).map_err(text)?;
        Ok(Some(report))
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
}

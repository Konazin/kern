//! Keeps every path the model gives inside the project.

use std::io;
use std::path::{Component, Path, PathBuf};

use crate::journal::fingerprint;

/// Folders that are noise for a model and expensive to walk.
const SKIPPED: [&str; 9] = [".git", ".kern", "node_modules", "venv", ".venv", "__pycache__", "target", "dist", "build"];

#[derive(Clone, Debug)]
pub struct Workspace {
    root: PathBuf,
}

impl Workspace {
    pub fn new(root: &Path) -> io::Result<Self> {
        let root = dunce::canonicalize(root)?;
        if !root.is_dir() {
            return Err(io::Error::new(io::ErrorKind::NotADirectory, "the project must be a folder"));
        }
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Short name that is always the same for this folder, for data kept outside it.
    pub fn id(&self) -> String {
        fingerprint(self.root.as_os_str().as_encoded_bytes())[..16].to_string()
    }

    /// Real location of `value`, following links, or an error when it leaves the project.
    /// The file itself does not need to exist.
    pub fn resolve(&self, value: &str) -> Result<PathBuf, String> {
        let outside = || format!("'{value}' is outside the project");
        if value.contains('\0') || value.starts_with('~') {
            return Err(outside());
        }
        let mut existing = self.root.join(value);
        let mut missing = Vec::new();
        // Only the part that exists can hold links, so resolve that and put the rest back.
        let real = loop {
            match dunce::canonicalize(&existing) {
                Ok(real) => break real,
                Err(_) if existing.symlink_metadata().is_ok() => return Err(outside()), // broken or looping link
                Err(_) => match existing.components().next_back() {
                    Some(Component::Normal(name)) => {
                        missing.push(name.to_os_string());
                        existing.pop();
                    }
                    _ => return Err(outside()),
                },
            }
        };
        let path = missing.iter().rev().fold(real, |path, name| path.join(name));
        if path.starts_with(&self.root) { Ok(path) } else { Err(outside()) }
    }

    /// What a path that starts with `/` means, when this computer has nothing there. Small models write `/main.py` for
    /// the `main.py` of the project, or put files in the folder of the exercises they learned from, such as
    /// `/testbed/a.py`, and keep doing it after being told. It allows nothing: the answer still goes through
    /// [`resolve`](Self::resolve).
    pub fn real_path<'a>(&self, value: &'a str) -> &'a str {
        let Some(path) = value.strip_prefix('/') else { return value };
        let (first, rest) = path.split_once('/').unwrap_or((path, ""));
        let known = |folder: &Path| folder.join(first).symlink_metadata().is_ok();
        match first {
            "" | "." | ".." => value,
            _ if known(Path::new("/")) => value,
            _ if known(&self.root) => path,
            // A new file at the top of the project.
            _ if rest.is_empty() && first.contains('.') => path,
            _ if rest.is_empty() => ".",
            _ => rest.trim_start_matches('/'),
        }
    }

    pub fn existing(&self, value: &str) -> Result<PathBuf, String> {
        let path = self.resolve(self.real_path(value))?;
        if path.exists() { Ok(path) } else { Err(format!("'{value}' does not exist")) }
    }

    /// Like [`resolve`](Self::resolve), but refuses git's own files: a changed hook or config runs code later.
    pub fn writable(&self, value: &str) -> Result<PathBuf, String> {
        let path = self.resolve(self.real_path(value))?;
        if path == self.root || path.is_dir() {
            return Err(format!("'{value}' is a folder"));
        }
        let internal = path
            .strip_prefix(&self.root)
            .is_ok_and(|p| p.components().any(|c| c.as_os_str().eq_ignore_ascii_case(".git")));
        if internal { Err(format!("'{value}' belongs to git and cannot be edited")) } else { Ok(path) }
    }

    /// Project-relative name with `/`, the same on Windows and Linux.
    pub fn relative(&self, path: &Path) -> String {
        let relative = path.strip_prefix(&self.root).unwrap_or(path);
        let parts: Vec<_> = relative.components().map(|c| c.as_os_str().to_string_lossy()).collect();
        if parts.is_empty() { ".".into() } else { parts.join("/") }
    }

    /// Regular files under `start`, in a stable order, without ignored folders or links.
    pub fn files(&self, start: &Path) -> impl Iterator<Item = PathBuf> + use<> {
        ignore::WalkBuilder::new(start)
            .hidden(false)
            .require_git(false)
            .sort_by_file_name(|a, b| a.cmp(b))
            .filter_entry(|entry| {
                let folder = entry.file_type().is_some_and(|kind| kind.is_dir());
                entry.depth() == 0 || !folder || !SKIPPED.iter().any(|name| entry.file_name() == *name)
            })
            .build()
            .flatten()
            .filter(|entry| entry.file_type().is_some_and(|kind| kind.is_file()))
            .map(ignore::DirEntry::into_path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_inside_the_project() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("app");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(base.path().join("secret"), "x").unwrap();
        let workspace = Workspace::new(&root).unwrap();

        assert_eq!(workspace.relative(&workspace.resolve("src/new/deep.rs").unwrap()), "src/new/deep.rs");
        assert_eq!(workspace.relative(&workspace.resolve("src/../a.rs").unwrap()), "a.rs");
        for bad in ["../secret", "src/../../secret", "~/x", "nope/../../secret"] {
            assert!(workspace.resolve(bad).is_err(), "{bad}");
        }
        assert!(workspace.resolve(base.path().join("secret").to_str().unwrap()).is_err());
        for bad in [".git/hooks/pre-commit", ".GIT/config", "src", "."] {
            assert!(workspace.writable(bad).is_err(), "{bad}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_does_not_exist_means_the_project() {
        let base = tempfile::tempdir().unwrap();
        std::fs::write(base.path().join("a.py"), "").unwrap();
        let workspace = Workspace::new(base.path()).unwrap();
        assert_eq!(workspace.existing("/testbed/a.py").unwrap(), workspace.root().join("a.py"));
        assert_eq!(workspace.existing("/testbed").unwrap(), workspace.root());
        assert_eq!(workspace.writable("/testbed/new.py").unwrap(), workspace.root().join("new.py"));
        for bad in ["/etc/passwd", "/testbed/../../etc/passwd", "/testbed/.git/config", "/", "/../etc/passwd", "/tmp"] {
            assert!(workspace.writable(bad).is_err(), "{bad}");
        }
        assert!(workspace.existing("/testbed//etc/passwd").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_slash_in_front_means_the_top_of_the_project() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("app");
        std::fs::create_dir_all(root.join("lib-of-it")).unwrap();
        std::fs::create_dir_all(root.join("etc")).unwrap();
        for file in ["main.py", "lib-of-it/a.py", "etc/passwd", "../secret.py"] {
            std::fs::write(root.join(file), "").unwrap();
        }
        std::os::unix::fs::symlink(base.path(), root.join("out")).unwrap();
        let workspace = Workspace::new(&root).unwrap();
        for (asked, file) in [
            ("main.py", "main.py"),
            ("./main.py", "main.py"),
            ("/main.py", "main.py"),
            ("/testbed/main.py", "main.py"),
            ("/lib-of-it/a.py", "lib-of-it/a.py"),
        ] {
            assert_eq!(workspace.existing(asked).unwrap(), workspace.root().join(file), "{asked}");
        }
        assert_eq!(workspace.writable("/new.py").unwrap(), workspace.root().join("new.py"));
        assert_eq!(workspace.writable("/lib-of-it/b.py").unwrap(), workspace.root().join("lib-of-it/b.py"));
        assert_eq!(workspace.existing("/new.py").unwrap_err(), "'/new.py' does not exist");
        // The computer's own files win over the ones of the project with the same name, and stay out of reach.
        let outside = ["/etc/passwd", "../secret.py", "/../secret.py", "/lib-of-it/../../secret.py", "/out/secret.py"];
        for bad in outside.into_iter().chain(["/testbed/../../secret.py", "//main.py", "/lib-of-it/../.git/config"]) {
            assert!(workspace.writable(bad).is_err(), "{bad}");
            assert!(workspace.existing(bad).is_err(), "{bad}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn links_cannot_lead_outside() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("app");
        std::fs::create_dir_all(&root).unwrap();
        std::os::unix::fs::symlink(base.path(), root.join("out")).unwrap();
        std::os::unix::fs::symlink(base.path().join("ghost"), root.join("broken")).unwrap();
        let workspace = Workspace::new(&root).unwrap();
        assert!(workspace.resolve("out/file").is_err());
        assert!(workspace.resolve("broken").is_err());
    }
}

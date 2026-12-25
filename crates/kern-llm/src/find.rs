//! Which `llama-server` to use when the computer has more than one.

use std::env;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// What people install and build by hand gets old, and an old server can be four times slower with a model that does not
/// fit on the card. Programs that bring their own keep it up to date.
const OTHERS: [&str; 2] = [".local/bin", ".unsloth/llama.cpp"];

/// The newest server on this computer. A path that the person wrote is used as it is.
pub fn newest_server(asked: &Path) -> PathBuf {
    if asked.components().count() != 1 || asked.is_file() {
        return asked.into();
    }
    let home = env::home_dir().unwrap_or_default();
    let path = env::var_os("PATH").unwrap_or_default();
    let name = asked.with_extension(env::consts::EXE_EXTENSION);
    newest(env::split_paths(&path).chain(OTHERS.map(|folder| home.join(folder))).map(|folder| folder.join(&name)))
        .unwrap_or_else(|| asked.into())
}

fn newest(places: impl Iterator<Item = PathBuf>) -> Option<PathBuf> {
    let mut found: Vec<(PathBuf, PathBuf)> = Vec::new();
    for place in places {
        // The same program is often there twice, through a link.
        if let Ok(real) = place.canonicalize()
            && real.is_file()
            && !found.iter().any(|(_, known)| *known == real)
        {
            found.push((place, real));
        }
    }
    if found.len() < 2 {
        return found.pop().map(|(place, _)| place);
    }
    // Between equals, the one that comes first on PATH.
    found.into_iter().rev().map(|(place, _)| place).max_by_key(|place| build(place).unwrap_or(0))
}

/// The number that llama.cpp gives to each version, which only grows.
pub fn build(server: &Path) -> Option<u32> {
    let output = Command::new(server).arg("--version").stdin(Stdio::null()).output().ok()?;
    number(&String::from_utf8_lossy(&[output.stderr, output.stdout].concat()))
}

fn number(version: &str) -> Option<u32> {
    let line = version.lines().find(|line| line.trim_start().starts_with("version:"))?;
    // `version: 1.2.0-dev (build 13656, commit 4ceeb58a8)`, and before that `version: 6469 (856ed0947)`.
    let from = line.split_once("build ").or_else(|| line.split_once("version:"))?.1.trim_start();
    from.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_build_is_read_from_old_and_new_versions() {
        assert_eq!(number("version: 1.2.0-dev (build 13656, commit 4ceeb58a8)\nbuilt with GNU"), Some(13656));
        assert_eq!(number("load_backend: loaded\nversion: 6469 (856ed0947)\n"), Some(6469));
        assert_eq!(number("something else"), None);
    }

    #[cfg(unix)]
    #[test]
    fn the_newest_server_wins_and_a_written_path_is_kept() {
        use std::os::unix::fs::PermissionsExt;
        let base = tempfile::tempdir().unwrap();
        let server = |name: &str, build: u32| {
            let file = base.path().join(name);
            std::fs::write(&file, format!("#!/bin/sh\necho 'version: 1.0 (build {build}, commit a)' >&2\n")).unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
            file
        };
        let (old, new, same) = (server("old", 100), server("new", 200), server("same", 200));
        assert_eq!(newest([old.clone(), new.clone(), same].into_iter()), Some(new));
        assert_eq!(newest([base.path().join("none"), old.clone()].into_iter()), Some(old.clone()));
        assert_eq!(newest_server(&old), old);
    }
}

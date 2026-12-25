//! Folders that can be opened in a tab, and how their paths are shown.

use std::fs;
use std::path::{MAIN_SEPARATOR, MAIN_SEPARATOR_STR, Path, PathBuf};

use directories::BaseDirs;

const FILE: &str = "projects";
/// The latest group of tabs, each with its conversation.
const TABS: &str = "tabs";
/// Projects remembered from other days.
const REMEMBERED: usize = 20;
/// Folders listed at once.
const LISTED: usize = 300;

fn home() -> Option<PathBuf> {
    BaseDirs::new().map(|folders| folders.home_dir().to_path_buf())
}

/// The path as people write it, with `~` for their own folder.
pub fn shown(path: &Path) -> String {
    match home().as_deref().and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~{MAIN_SEPARATOR}{}", rest.display()),
        None => path.display().to_string(),
    }
}

pub fn name(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

/// Folder that holds this one, without the middle when it does not fit: `~/…/work/api`.
pub fn place(path: &Path, width: usize) -> String {
    let full = path.parent().map(shown).unwrap_or_default();
    if full.chars().count() <= width {
        return full;
    }
    let parts: Vec<&str> = full.split(MAIN_SEPARATOR).collect();
    let short = |skip: usize| {
        let end = parts[skip..].join(MAIN_SEPARATOR_STR);
        format!("{}{MAIN_SEPARATOR}…{MAIN_SEPARATOR}{end}", parts[0])
    };
    (2..parts.len()).map(short).find(|text| text.chars().count() <= width).unwrap_or_else(|| "…".into())
}

/// Projects used before and the ones next to this one.
pub fn suggestions(data: &Path, current: &Path) -> Vec<PathBuf> {
    let mut found = remembered(data);
    found.extend(current.parent().map(|parent| folders(parent, false)).unwrap_or_default());
    let mut unique: Vec<PathBuf> = Vec::new();
    for path in found {
        if path != current && !unique.contains(&path) && path.is_dir() {
            unique.push(path);
        }
    }
    unique
}

/// The projects already used, the latest first.
pub fn remembered(data: &Path) -> Vec<PathBuf> {
    let text = fs::read_to_string(data.join(FILE)).unwrap_or_default();
    text.lines().filter(|line| !line.is_empty()).map(PathBuf::from).collect()
}

pub fn remember(data: &Path, project: &Path) {
    let mut list = remembered(data);
    list.retain(|path| path != project);
    list.insert(0, project.to_path_buf());
    let lines: Vec<String> = list.iter().take(REMEMBERED).map(|path| path.display().to_string()).collect();
    // Only a convenience, so nothing stops when it cannot be saved.
    let _ = fs::write(data.join(FILE), lines.join("\n"));
}

/// Each project that was open with others, and its conversation.
pub fn last_tabs(data: &Path) -> Vec<(PathBuf, Option<u64>)> {
    let text = fs::read_to_string(data.join(TABS)).unwrap_or_default();
    let tabs = text.lines().filter_map(|line| line.split_once(' '));
    tabs.map(|(id, path)| (PathBuf::from(path), id.parse().ok())).filter(|(path, _)| path.is_dir()).collect()
}

pub fn save_tabs(data: &Path, tabs: &[(PathBuf, Option<u64>)]) {
    let line = |(path, id): &(PathBuf, Option<u64>)| {
        format!("{} {}\n", id.map_or("-".into(), |id| id.to_string()), path.display())
    };
    let _ = fs::write(data.join(TABS), tabs.iter().map(line).collect::<String>());
}

fn folders(parent: &Path, hidden: bool) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(parent) else { return Vec::new() };
    let visible = |path: &PathBuf| hidden || !name(path).starts_with('.');
    let mut list: Vec<PathBuf> =
        entries.flatten().map(|entry| entry.path()).filter(|path| visible(path) && path.is_dir()).collect();
    list.sort_by_key(|path| name(path).to_lowercase());
    list.truncate(LISTED);
    list
}

/// Whether the person is writing a path, not looking for a name.
pub fn is_path(text: &str) -> bool {
    text.starts_with('~') || text.contains(['/', MAIN_SEPARATOR])
}

/// The folder being written, then the ones inside it, each as the person would write it.
pub fn complete(written: &str) -> Vec<(String, PathBuf)> {
    if written == "~" {
        return complete(&format!("~{MAIN_SEPARATOR}"));
    }
    let end = written.rfind(['/', MAIN_SEPARATOR]).map_or(0, |at| at + 1);
    let (start, last) = written.split_at(end);
    let real = match (start.strip_prefix('~'), home()) {
        (Some(rest), Some(home)) => home.join(rest.trim_start_matches(['/', MAIN_SEPARATOR])),
        _ => PathBuf::from(start),
    };
    let mut list = Vec::new();
    if last.is_empty() && real.is_dir() {
        list.push((start.to_string(), real.clone()));
    }
    list.extend(
        folders(&real, last.starts_with('.')).into_iter().map(|path| (format!("{start}{}", name(&path)), path)),
    );
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn long_paths_lose_the_middle() {
        let path = Path::new("/srv/clients/north/shops/api");
        assert_eq!(place(path, 40), "/srv/clients/north/shops");
        assert_eq!(place(path, 16), "/…/north/shops");
        assert_eq!(place(path, 3), "…");
    }

    #[test]
    fn suggests_neighbours_and_remembers_the_latest_first() {
        let folder = tempfile::tempdir().unwrap();
        let [a, b, c] = ["a", "b", "c"].map(|name| folder.path().join("work").join(name));
        for path in [&a, &b, &c] {
            fs::create_dir_all(path).unwrap();
        }
        remember(folder.path(), &b);
        remember(folder.path(), &c);
        assert_eq!(suggestions(folder.path(), &a), [c, b]);
    }

    #[test]
    fn the_tabs_of_last_time_come_back_while_their_folders_exist() {
        let folder = tempfile::tempdir().unwrap();
        let with_space = folder.path().join("my shop");
        fs::create_dir(&with_space).unwrap();
        let tabs = [(with_space, Some(7)), (folder.path().to_path_buf(), None)];
        save_tabs(folder.path(), &[tabs[0].clone(), (folder.path().join("gone"), None), tabs[1].clone()]);
        assert_eq!(last_tabs(folder.path()), tabs);
    }

    #[test]
    #[cfg(unix)]
    fn completes_a_path_being_written() {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir_all(folder.path().join("api/.git")).unwrap();
        let start = format!("{}/", folder.path().display());
        let names = |written: &str| complete(written).into_iter().map(|(text, _)| text).collect::<Vec<_>>();
        assert_eq!(names(&start), [start.clone(), format!("{start}api")]);
        assert_eq!(names(&format!("{start}ap")), [format!("{start}api")]);
        assert_eq!(names(&format!("{start}api/.")), [format!("{start}api/.git")]);
    }
}

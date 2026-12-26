//! Reading, searching and editing project files.

use std::fs;
use std::io::Write;
use std::path::Path;

use regex::RegexBuilder;
use similar::{DiffOp, TextDiff};

use crate::workspace::Workspace;

const FILE_LIMIT: u64 = 1_000_000;
const READ_LINES: usize = 300;
/// Characters returned by one read. A small model's window cannot take more.
const READ_CHARS: usize = 8000;
const SEARCH_BYTES: u64 = 20_000_000;

pub fn list(workspace: &Workspace, path: &str, limit: usize) -> Result<String, String> {
    let start = workspace.existing(path)?;
    if !start.is_dir() {
        return Err(format!("'{path}' is not a folder"));
    }
    let mut names: Vec<_> = workspace.files(&start).take(limit + 1).map(|p| workspace.relative(&p)).collect();
    if names.is_empty() {
        return Ok("No files found.".into());
    }
    if names.len() > limit {
        names.truncate(limit);
        names.push(format!("[more files exist; only the first {limit} are shown]"));
    }
    Ok(names.join("\n"))
}

pub fn search(workspace: &Workspace, pattern: &str, path: &str, limit: usize) -> Result<String, String> {
    let start = workspace.existing(path)?;
    let regex = RegexBuilder::new(pattern)
        .size_limit(1 << 20)
        .build()
        // Small models often search for code such as `foo(`, which is not a valid expression.
        .or_else(|_| RegexBuilder::new(&regex::escape(pattern)).build())
        .map_err(|error| error.to_string())?;
    let (mut found, mut scanned) = (Vec::new(), 0);
    for file in workspace.files(&start) {
        let size = file.metadata().map_or(0, |m| m.len());
        if size > FILE_LIMIT {
            continue;
        }
        scanned += size;
        if scanned > SEARCH_BYTES {
            found.push("[search stopped: too many files; pass a narrower path]".to_string());
            break;
        }
        let Ok(bytes) = fs::read(&file) else { continue };
        if bytes.contains(&0) {
            continue; // binary
        }
        let name = workspace.relative(&file);
        for (number, line) in String::from_utf8_lossy(&bytes).lines().enumerate() {
            if regex.is_match(line) {
                if found.len() == limit {
                    found.push(format!("[more matches exist; only the first {limit} are shown]"));
                    return Ok(found.join("\n"));
                }
                found.push(format!("{name}:{}: {}", number + 1, clip(line, 300)));
            }
        }
    }
    Ok(if found.is_empty() { "No matches found.".into() } else { found.join("\n") })
}

pub fn read(workspace: &Workspace, path: &str, start: usize, end: Option<usize>) -> Result<String, String> {
    let file = workspace.existing(path)?;
    if !file.is_file() {
        return Err(format!("'{path}' is not a file"));
    }
    if file.metadata().map_err(|e| e.to_string())?.len() > FILE_LIMIT {
        return Err(format!("'{path}' is larger than 1 MB; use search_files"));
    }
    let bytes = fs::read(&file).map_err(|e| e.to_string())?;
    if bytes.contains(&0) {
        return Err(format!("'{path}' is a binary file"));
    }
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return Ok("[the file is empty]".into());
    }
    if start > lines.len() {
        return Err(format!("'{path}' has only {} lines", lines.len()));
    }
    let end = end.unwrap_or(start + READ_LINES - 1).min(lines.len());
    let mut output = String::new();
    let mut last = start - 1;
    for (index, line) in lines.iter().enumerate().take(end).skip(start - 1) {
        let row = format!("{}: {}\n", index + 1, clip(line, 2000));
        if !output.is_empty() && output.len() + row.len() > READ_CHARS {
            break;
        }
        output.push_str(&row);
        last = index + 1;
    }
    if last < lines.len() {
        output.push_str(&format!("[lines {start}-{last} of {}; continue with start_line {}]", lines.len(), last + 1));
    }
    Ok(output.trim_end().to_string())
}

fn clip(line: &str, limit: usize) -> String {
    if line.chars().count() <= limit { line.to_string() } else { line.chars().take(limit).collect::<String>() + "…" }
}

/// Exact bytes of a file before a change, or `None` when it does not exist yet.
pub fn snapshot(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match fs::metadata(path) {
        Ok(info) if !info.is_file() => Err("the path is not a regular file".into()),
        Ok(info) if info.len() > FILE_LIMIT => Err("the file is larger than 1 MB".into()),
        Ok(_) => fs::read(path).map(Some).map_err(|e| e.to_string()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

/// New text of a file after replacing one exact passage.
pub fn replace_once(original: &str, old: &str, new: &str) -> Result<String, String> {
    if old.is_empty() {
        return Err("old_text is empty; use write_file to create a file".into());
    }
    if old == new {
        return Err("old_text and new_text are the same".into());
    }
    let mut attempts = vec![(old.to_string(), new.to_string())];
    // Models copy the `12: ` prefix from read_file, and write `\n` in files that use `\r\n`.
    if let Some(bare) = without_line_numbers(old) {
        attempts.push((bare, without_line_numbers(new).unwrap_or_else(|| new.to_string())));
    }
    if original.contains("\r\n") {
        let windows = |text: &str| text.replace("\r\n", "\n").replace('\n', "\r\n");
        attempts = attempts.into_iter().map(|(old, new)| (windows(&old), windows(&new))).collect();
    }
    for (old, new) in &attempts {
        match original.matches(old.as_str()).count() {
            0 => {}
            1 => return Ok(original.replacen(old.as_str(), new, 1)),
            count => {
                return Err(format!(
                    "old_text matches {count} places; include more surrounding lines so it matches once"
                ));
            }
        }
    }
    // Without this hint a small model sends the same edit again and again.
    if attempts.iter().any(|(_, new)| new.trim().len() > 10 && original.contains(new.as_str())) {
        return Err("old_text was not found, but new_text is already in the file, so this edit was probably made \
                    before. Go on to the next step"
            .into());
    }
    Err("old_text was not found. Read the file again and copy the exact text, including indentation".into())
}

fn without_line_numbers(text: &str) -> Option<String> {
    text.split('\n')
        .map(|line| {
            let (number, rest) = line.split_once(':')?;
            let numeric = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
            numeric.then(|| rest.strip_prefix(' ').unwrap_or(rest))
        })
        .collect::<Option<Vec<_>>>()
        .map(|lines| lines.join("\n"))
}

/// Lines around each change of a diff.
const CONTEXT: usize = 3;

pub fn diff(name: &str, old: &str, new: &str) -> String {
    TextDiff::from_lines(old, new).unified_diff().context_radius(CONTEXT).header(name, name).to_string()
}

/// The new text without some parts of its diff, which stay as they were.
pub fn without(old: &str, new: &str, refused: &[usize]) -> String {
    let diff = TextDiff::from_lines(old, new);
    let groups = diff.grouped_ops(CONTEXT);
    let stays = |op: &DiffOp| refused.iter().any(|&part| groups.get(part).is_some_and(|ops| ops.contains(op)));
    let pick = |op: &DiffOp| match stays(op) {
        true => op.old_range().filter_map(|line| diff.old_slice(line)).collect::<String>(),
        false => op.new_range().filter_map(|line| diff.new_slice(line)).collect(),
    };
    diff.ops().iter().map(pick).collect()
}

/// The same choice on the text of the diff: the parts that were accepted, and the ones that were not.
pub fn split_diff(diff: &str, refused: &[usize]) -> (String, String) {
    let (mut kept, mut left) = (String::new(), String::new());
    let mut part = None;
    for line in diff.split_inclusive('\n') {
        if line.starts_with("@@") {
            part = Some(part.map_or(0, |part| part + 1));
        }
        match part {
            None => kept.push_str(line),
            Some(part) if refused.contains(&part) => left.push_str(line),
            Some(_) => kept.push_str(line),
        }
    }
    (kept, left)
}

/// Replaces the whole file in one step, so a crash never leaves half of it. `None` deletes the file.
pub fn write_atomic(path: &Path, content: Option<&[u8]>) -> std::io::Result<()> {
    let Some(content) = content else { return fs::remove_file(path) };
    let folder = path.parent().ok_or_else(|| std::io::Error::other("the path has no folder"))?;
    fs::create_dir_all(folder)?;
    let mut temporary = tempfile::Builder::new().prefix(".kern-").tempfile_in(folder)?;
    temporary.write_all(content)?;
    temporary.as_file().sync_all()?;
    match fs::metadata(path) {
        Ok(info) => fs::set_permissions(temporary.path(), info.permissions())?,
        Err(_) => default_permissions(temporary.path())?,
    }
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}

/// Temporary files are private to the user; a new source file should have the usual mode instead.
#[cfg(unix)]
fn default_permissions(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    // SAFETY: umask only swaps a number in this process, and the second call puts the old one back.
    let mask = unsafe {
        let mask = libc::umask(0o022);
        libc::umask(mask);
        mask
    };
    fs::set_permissions(path, fs::Permissions::from_mode(0o666 & !(mask as u32)))
}

#[cfg(windows)]
fn default_permissions(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refused_parts_of_a_change_stay_as_they_were() {
        let lines = |changes: &[usize]| -> String {
            (0..40).map(|n| format!("{n}{}\n", if changes.contains(&n) { " new" } else { "" })).collect()
        };
        let (old, new) = (lines(&[]), lines(&[2, 20, 39]));
        assert_eq!(without(&old, &new, &[]), new);
        assert_eq!(without(&old, &new, &[1]), lines(&[2, 39]));
        assert_eq!(without(&old, &new, &[0, 1, 2]), old);
        let (kept, left) = split_diff(&diff("a", &old, &new), &[1]);
        assert!(kept.contains("+2 new") && kept.contains("+39 new") && !kept.contains("+20 new"));
        assert!(left.starts_with("@@") && left.contains("-20\n+20 new") && !left.contains("39"));
    }

    #[test]
    fn edits_need_one_exact_match() {
        assert_eq!(replace_once("a\nb\n", "b", "c").unwrap(), "a\nc\n");
        assert!(replace_once("b b", "b", "c").unwrap_err().contains("2 places"));
        assert!(replace_once("a", "z", "c").unwrap_err().contains("not found"));
        assert!(replace_once("a", "", "c").is_err());
        assert!(replace_once("    return n * 2\n", "return n * 3", "return n * 2").unwrap_err().contains("already"));
    }

    #[test]
    fn edits_forgive_line_numbers_and_windows_endings() {
        assert_eq!(
            replace_once("def f():\n    return 1\n", "2:     return 1", "2:     return 2").unwrap(),
            "def f():\n    return 2\n"
        );
        assert_eq!(replace_once("a\r\nb\r\n", "a\nb", "a\nc").unwrap(), "a\r\nc\r\n");
    }

    #[test]
    fn long_files_say_how_to_continue() {
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join("long.txt"), (1..=700).map(|n| format!("linha {n}\n")).collect::<String>())
            .unwrap();
        let workspace = Workspace::new(folder.path()).unwrap();
        assert!(
            read(&workspace, "long.txt", 1, None)
                .unwrap()
                .ends_with("[lines 1-300 of 700; continue with start_line 301]")
        );
        assert_eq!(read(&workspace, "long.txt", 700, None).unwrap(), "700: linha 700");
        assert!(read(&workspace, "long.txt", 701, None).is_err());
    }

    #[test]
    fn search_accepts_code_that_is_not_a_regex() {
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join("a.py"), "x = f(1)\n").unwrap();
        let workspace = Workspace::new(folder.path()).unwrap();
        assert_eq!(search(&workspace, "f(", ".", 5).unwrap(), "a.py:1: x = f(1)");
    }
}

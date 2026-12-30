//! Reading, searching and editing project files.

use std::fs;
use std::io::Write;
use std::path::Path;

use regex::RegexBuilder;
use similar::{DiffOp, TextDiff};

use crate::secrets::{is_secret, refusal};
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
    if keeps_secrets(&start) {
        return Err(refusal(path));
    }
    for file in workspace.files(&start).filter(|file| !keeps_secrets(file)) {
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
    if keeps_secrets(&file) {
        return Err(refusal(path));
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

/// The path is the real one, so a link with another name does not hide it.
pub fn keeps_secrets(file: &Path) -> bool {
    file.file_name().is_some_and(|name| is_secret(&name.to_string_lossy()))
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

/// A longer passage is better read again than repeated in an error.
const CLOSE_LINES: usize = 20;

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
            // The same insertion again, such as an import: what goes in already surrounds the place.
            1 if new.contains(old.as_str()) && surrounds(original, old, new) => return Ok(original.into()),
            1 => return Ok(original.replacen(old.as_str(), new, 1)),
            count => {
                return Err(format!(
                    "old_text matches {count} places; include more surrounding lines so it matches once"
                ));
            }
        }
    }
    if let Some(text) = replace_loosely(original, &attempts) {
        return Ok(text);
    }
    // Reading the whole file again rarely helps, since what comes back is what was misread before.
    let close = attempts.iter().rev().find_map(|(old, _)| closest(original, old));
    // Without this hint a small model sends the same edit again and again. The new text may also be somewhere else, so
    // it only counts when nothing else looks like the old one.
    let done = attempts.iter().any(|(_, new)| {
        let new = new.trim();
        new.len() > 10 && original.contains(new) && close.is_none_or(|(_, text)| overlap(original, text, new))
    });
    if done {
        return Err("old_text was not found, but new_text is already in the file, so this edit was probably made \
                    before. If something else is still wrong, read the file"
            .into());
    }
    Err(match close {
        Some((line, text)) => format!(
            "old_text was not found. The closest text starts at line {line}. Copy it exactly as it is here:\n{text}"
        ),
        None => "old_text was not found. Read the file again and copy the exact text, including indentation".into(),
    })
}

/// Whether the only `old` of the file is already inside a `new`.
fn surrounds(original: &str, old: &str, new: &str) -> bool {
    let Some(at) = original.find(old) else { return false };
    original.match_indices(new).any(|(start, _)| start <= at && at + old.len() <= start + new.len())
}

/// Whether `part`, a slice of `original`, shares some of its letters with a `new`.
fn overlap(original: &str, part: &str, new: &str) -> bool {
    let start = part.as_ptr() as usize - original.as_ptr() as usize;
    original.match_indices(new).any(|(at, _)| at < start + part.len() && start < at + new.len())
}

/// Where each line with text starts and ends, without the spaces at its end.
fn full_lines(text: &str) -> Vec<(usize, &str)> {
    let mut start = 0;
    let lines = text.split_inclusive('\n').map(|line| {
        start += line.len();
        (start - line.len(), line.trim_end())
    });
    lines.filter(|(_, line)| !line.is_empty()).collect()
}

/// The same edit when `old` got wrong only the empty lines, the spaces at the end of a line, or a few letters of one
/// line. Small models drop a quote while copying, and then drop it again in every attempt. Indentation still counts.
fn replace_loosely(original: &str, attempts: &[(String, String)]) -> Option<String> {
    let lines = full_lines(original);
    let only = |old: &[&str], alike: &dyn Fn(&str, &str) -> bool, wrong: usize| {
        let fits = |at: &&[(usize, &str)]| {
            let mut different = at.iter().zip(old).filter(|((_, line), old)| line != *old);
            different.by_ref().take(wrong).all(|((_, line), old)| alike(line, old)) && different.next().is_none()
        };
        let mut places = lines.windows(old.len()).filter(fits);
        places.next().filter(|_| places.next().is_none()).map(<[_]>::to_vec)
    };
    attempts.iter().find_map(|(old, new)| {
        let old: Vec<&str> = full_lines(old).into_iter().map(|(_, line)| line).collect();
        if old.is_empty() {
            return None;
        }
        let place = only(&old, &|_, _| false, 0).or_else(|| {
            // With fewer lines around it, a similar line could be another one.
            (old.len() >= 3).then(|| only(&old, &nearly_same, 1)).flatten()
        })?;
        let mut new = new.trim_end().to_string();
        // A line that was only copied to say where the edit goes keeps what the file has.
        for ((_, line), old) in place.iter().zip(&old).filter(|((_, line), old)| line != *old) {
            let copied = |text: &str| if text.trim_end() == *old { line.to_string() } else { text.to_string() };
            new = new.split('\n').map(copied).collect::<Vec<_>>().join("\n");
        }
        let (end, last) = place[place.len() - 1];
        Some(format!("{}{new}{}", &original[..place[0].0], &original[end + last.len()..]))
    })
}

/// True when only a few punctuation marks are different. Another number or name may be another line, or an old version.
fn nearly_same(a: &str, b: &str) -> bool {
    let words = |text: &str| text.chars().filter(|c| c.is_alphanumeric() || *c == '_').collect::<String>();
    let marks = |text: &str| text.chars().filter(|c| !c.is_alphanumeric() && !c.is_whitespace()).count();
    let indent = |text: &str| text.len() - text.trim_start().len();
    words(a).len() >= 5 && words(a) == words(b) && indent(a) == indent(b) && marks(a).abs_diff(marks(b)) <= 2
}

/// The part of the file most like `old`, with the number of its first line.
fn closest<'a>(original: &'a str, old: &str) -> Option<(usize, &'a str)> {
    let lines = full_lines(original);
    let old: Vec<&str> = old.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
    // Comparing every line of a huge file would take seconds.
    if old.is_empty() || old.len() > CLOSE_LINES || lines.len() * old.len() > 20_000 {
        return None;
    }
    let score = |at: &[(usize, &str)]| -> f32 {
        at.iter().zip(&old).map(|((_, line), old)| TextDiff::from_chars(line.trim(), *old).ratio()).sum()
    };
    let size = old.len().min(lines.len());
    let best = lines.windows(size.max(1)).map(|at| (score(at), at)).max_by(|a, b| a.0.total_cmp(&b.0))?;
    if best.0 < old.len() as f32 * 0.7 {
        return None;
    }
    let (start, (end, last)) = (best.1[0].0, best.1[size - 1]);
    Some((original[..start].lines().count() + 1, &original[start..end + last.len()]))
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
    fn edits_forgive_empty_lines_and_spaces_at_the_end() {
        let file = "import re\n\n\ndef a():  \n    return 1\n\n\ndef b():\n    return a()\n";
        let edited = replace_once(file, "import re\n\ndef a():\n    return 1\n", "from x import a\n").unwrap();
        assert_eq!(edited, "from x import a\n\n\ndef b():\n    return a()\n");
        // Two places, or another indentation, are not the same passage.
        assert!(replace_once("a \n\nb\n\na \n\nb\n", "a\nb", "c").is_err());
        assert!(replace_once(file, "def b():\n\n  return a()", "c").is_err());
    }

    #[test]
    fn edits_forgive_a_dropped_quote() {
        let file = "import re\n\n\ndef slug(text):\n    text = text.lower()\n    return text.strip('-')\n\n\nx = 1\n";
        let old = "def slug(text):\n    text = text.lower()\n    return text.strip('-)";
        assert_eq!(replace_once(file, old, "y = 2").unwrap(), "import re\n\n\ny = 2\n\n\nx = 1\n");
        let kept = "def slug(text):\n    return text.strip('-)";
        assert!(replace_once(file, old, kept).unwrap().contains("def slug(text):\n    return text.strip('-')\n"));
        // Another name or number is another line, and one or two lines are too few to be sure.
        assert!(replace_once(file, &old.replace("lower", "upper").replace("-)", "-')"), "y").is_err());
        assert!(replace_once(file, "    return text.strip('-)", "y").is_err());
    }

    #[test]
    fn an_insertion_is_made_once() {
        let once = replace_once("import a\nx = 1\n", "import a\n", "import a\nimport b\n").unwrap();
        assert_eq!(once, "import a\nimport b\nx = 1\n");
        assert_eq!(replace_once(&once, "import a\n", "import a\nimport b\n").unwrap(), once);
        // The same text in another place says nothing about this one.
        let file = "def a():\n    x()\n    y()\n\ndef b():\n    z()\n";
        assert!(replace_once(file, "    z()", "    x()\n    y()\n    z()").unwrap().ends_with("    y()\n    z()\n"));
    }

    #[test]
    fn an_edit_only_counts_as_made_where_it_belongs() {
        let file =
            "def a(self):\n    return sum(self.items)\n\ndef b(self):\n    return self.itens[0] + self.items[1]\n";
        let missed = |old| replace_once(file, old, "    return sum(self.items)").unwrap_err();
        assert!(missed("    return self.items[0] + self.items[1]").contains("line 5"));
        assert!(missed("    return max(self.items)").contains("already"));
        assert!(missed("    while True: pass").contains("already"));
    }

    #[test]
    fn a_missed_edit_shows_what_is_there() {
        let file = "x = 1\n\ndef slug(text):\n    text = re.sub(r'[^a-z]+', '-', text)\n    return text\n";
        let error = replace_once(file, "def slug(text):\n    text = re.sub(r'[^a-z]', '-', text)\n", "").unwrap_err();
        assert!(error.contains("line 3") && error.ends_with("    text = re.sub(r'[^a-z]+', '-', text)"), "{error}");
        assert!(!replace_once(file, "class Other:\n    pass", "").unwrap_err().contains("closest"));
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

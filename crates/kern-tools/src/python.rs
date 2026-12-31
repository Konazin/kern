//! Tells the model right after an edit that Python cannot load the file. Small models write the whole project before
//! running any of it, so a forgotten import only shows up minutes later. Nothing of the project runs here.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use serde::Deserialize;

use crate::process::Limits;

const SCRIPT: &str = include_str!("python.py");
pub const LIMITS: Limits = Limits { timeout: Duration::from_secs(5), output: 20_000 };
/// Windows does not take a longer command.
const LONGEST_BEFORE: usize = 12_000;
const NAMES: usize = 5;

#[derive(Deserialize)]
pub struct Found {
    error: Option<String>,
    line: Option<usize>,
    names: BTreeMap<String, usize>,
    /// Names that the file already used without defining, before Kern touched it.
    pub before: Vec<String>,
}

pub fn is_python(file: &Path) -> bool {
    file.extension().is_some_and(|extension| extension == "py")
}

/// `before` is the text from before the first change, when there was a file.
pub fn command(file: &Path, before: Option<&str>) -> Vec<String> {
    // Isolated: neither the project nor the person's packages choose what is loaded.
    let mut argv = vec!["python".into(), "-I".into(), "-S".into(), "-c".into(), SCRIPT.into()];
    argv.push(file.to_string_lossy().into_owned());
    argv.extend(before.filter(|text| text.len() <= LONGEST_BEFORE && !text.contains('\0')).map(String::from));
    argv
}

/// `None` when this Python could not answer, such as one too old.
pub fn read(output: &str) -> Option<Found> {
    serde_json::from_str(output.trim().lines().last()?).ok()
}

/// What to tell the model. `known` are the names that were already like that.
pub fn problem(found: &Found, name: &str, text: &str, known: &[String]) -> Option<String> {
    if let Some(error) = &found.error {
        let line = found.line.unwrap_or(1);
        let code = text.lines().nth(line.saturating_sub(1)).unwrap_or_default().trim();
        let code: String = code.chars().take(160).collect();
        return Some(format!(
            "It was saved, but Python cannot load {name}. Fix this first:\nline {line}: {error}\n    {code}"
        ));
    }
    let mut names: Vec<_> = found.names.iter().filter(|(name, _)| !known.contains(name)).collect();
    names.sort_by_key(|(_, line)| **line);
    if names.is_empty() {
        return None;
    }
    let shown: Vec<_> = names.iter().take(NAMES).map(|(name, line)| format!("{name} (line {line})")).collect();
    Some(format!("It was saved, but {name} uses names that it never defines or imports: {}.", shown.join(", ")))
}

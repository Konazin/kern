//! Requests that the person repeats, each in a text file: `.kern/commands/review.md` becomes `/review`. They cost the
//! model nothing until they are used.

use std::fs;
use std::path::{Path, PathBuf};

use crate::config;

/// Where a project keeps them, from the most specific to the most general.
const IN_PROJECT: [&str; 2] = [".kern/commands", ".claude/commands"];
/// Characters of one of them. A small window has no room for more.
const LONGEST: usize = 6000;
/// Where what is written after the name goes.
const ARGUMENTS: &str = "$ARGUMENTS";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    pub name: String,
    pub about: String,
    text: String,
}

/// The ones of the project come first, and the first one with a name wins.
pub fn find(root: &Path) -> Vec<Saved> {
    let places = IN_PROJECT.iter().map(|place| root.join(place)).chain(config::commands_folder());
    find_in(&places.collect::<Vec<_>>())
}

fn find_in(places: &[PathBuf]) -> Vec<Saved> {
    let mut found: Vec<Saved> = Vec::new();
    for place in places {
        // The real folder, because a link inside a project could lead anywhere.
        let Ok(place) = fs::canonicalize(place) else { continue };
        let Ok(entries) = fs::read_dir(&place) else { continue };
        let files = entries.flatten().filter_map(|entry| fs::canonicalize(entry.path()).ok());
        let mut saved: Vec<Saved> =
            files.filter(|file| file.starts_with(&place)).filter_map(|f| Saved::read(&f)).collect();
        saved.retain(|new| found.iter().all(|old| old.name != new.name));
        saved.sort_by(|a, b| a.name.cmp(&b.name));
        found.extend(saved);
    }
    found
}

/// What a message that starts with the name of one of them asks for, or the message itself.
pub fn expand(root: &Path, message: String) -> String {
    let Some(rest) = message.trim_start().strip_prefix('/') else { return message };
    let (name, arguments) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    match find(root).iter().find(|saved| saved.name == name) {
        Some(saved) => saved.with(arguments.trim()),
        None => message,
    }
}

impl Saved {
    fn read(file: &Path) -> Option<Self> {
        if file.extension()? != "md" || !file.is_file() {
            return None;
        }
        let name = file.file_stem()?.to_str().filter(|name| !name.contains(char::is_whitespace))?.to_string();
        let text = fs::read_to_string(file).ok()?;
        let text = text.trim_start_matches('\u{feff}').trim();
        let header = text.strip_prefix("---\n").or_else(|| text.strip_prefix("---\r\n"));
        let (header, body) = header.and_then(|rest| rest.split_once("\n---")).unwrap_or(("", text));
        let body: String = body.trim().chars().take(LONGEST).collect();
        let about = header.lines().find_map(|line| line.strip_prefix("description:"));
        let about = about.map(|text| text.trim().trim_matches(['"', '\''])).filter(|text| !text.is_empty());
        let about = about.or_else(|| body.lines().next())?.trim_start_matches(['#', ' ']).chars().take(60).collect();
        Some(Self { name, about, text: body })
    }

    /// Whether the person still has something to write after the name.
    pub fn wants_more(&self) -> bool {
        self.text.contains(ARGUMENTS) || self.text.contains("$1")
    }

    fn with(&self, arguments: &str) -> String {
        if !self.wants_more() {
            return format!("{}\n\n{arguments}", self.text).trim_end().to_string();
        }
        // In one pass, so that a `$1` written by the person stays as it is.
        let words: Vec<&str> = arguments.split_whitespace().collect();
        let (mut done, mut rest) = (String::new(), self.text.as_str());
        while let Some(at) = rest.find('$') {
            done += &rest[..at];
            rest = &rest[at..];
            let digit = rest[1..].chars().next().and_then(|c| c.to_digit(10)).filter(|digit| *digit > 0);
            if let Some(after) = rest.strip_prefix(ARGUMENTS) {
                done += arguments;
                rest = after;
            } else if let Some(digit) = digit {
                done += words.get(digit as usize - 1).copied().unwrap_or_default();
                rest = &rest[2..];
            } else {
                done.push('$');
                rest = &rest[1..];
            }
        }
        done + rest
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_becomes_a_request() {
        let folder = tempfile::tempdir().unwrap();
        let place = folder.path().join(".kern/commands");
        fs::create_dir_all(&place).unwrap();
        let header = "---\ndescription: \"Revisa um arquivo\"\n---\nRevisa $1 em $2. Tudo: $ARGUMENTS. Custa $5 e $x\n";
        fs::write(place.join("revisar.md"), header).unwrap();
        fs::write(place.join("limpar.md"), "# Tira o que sobra\nSem mudar nomes.").unwrap();
        fs::write(place.join("nota.txt"), "x").unwrap();
        #[cfg(unix)]
        {
            fs::write(folder.path().join("fora.md"), "segredo").unwrap();
            std::os::unix::fs::symlink(folder.path().join("fora.md"), place.join("fora.md")).unwrap();
        }
        let found = find_in(&[place.clone(), place]);
        assert_eq!(
            found.iter().map(|s| (&*s.name, &*s.about)).collect::<Vec<_>>(),
            [("limpar", "Tira o que sobra"), ("revisar", "Revisa um arquivo")]
        );
        assert!(found[1].wants_more() && !found[0].wants_more());
        let expand = |text: &str| expand(folder.path(), text.into());
        assert_eq!(expand("/revisar a.py $1"), "Revisa a.py em $1. Tudo: a.py $1. Custa  e $x");
        assert_eq!(expand("/limpar"), "# Tira o que sobra\nSem mudar nomes.");
        assert_eq!(expand("/limpar só a.py"), "# Tira o que sobra\nSem mudar nomes.\n\nsó a.py");
        for same in ["/outro a", "/", "revisar a.py", "/etc/hosts tem o quê?"] {
            assert_eq!(expand(same), same);
        }
    }
}

//! Agent Skills (<https://agentskills.io>): folders with a `SKILL.md`. Only the name and the description are read at
//! first; the instructions and the other files wait until the model asks for them.

use std::fs;
use std::path::{Path, PathBuf};

use crate::process::shorten;

/// Where a project keeps its skills, from the most specific to the most general.
pub const IN_PROJECT: [&str; 3] = [".kern/skills", ".agents/skills", ".claude/skills"];
/// Bytes of one file that reach the model.
const SIZE: usize = 12_000;
/// Files named after the instructions.
const LISTED: usize = 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub folder: PathBuf,
}

/// The skills inside these folders. The first one with a name wins.
pub fn find(places: &[PathBuf]) -> Vec<Skill> {
    let mut found: Vec<Skill> = Vec::new();
    for place in places {
        // The real folder, because a link inside a project could lead anywhere.
        let Ok(place) = dunce::canonicalize(place) else { continue };
        let Ok(entries) = fs::read_dir(&place) else { continue };
        let mut skills: Vec<Skill> = entries
            .flatten()
            .filter_map(|entry| Skill::read(dunce::canonicalize(entry.path()).ok()?))
            .filter(|skill| skill.folder.starts_with(&place) && found.iter().all(|old| old.name != skill.name))
            .collect();
        skills.sort_by(|a, b| a.name.cmp(&b.name));
        found.extend(skills);
    }
    found
}

impl Skill {
    fn read(folder: PathBuf) -> Option<Self> {
        let text = fs::read_to_string(folder.join("SKILL.md")).ok()?;
        let (header, _) = split(&text)?;
        // The folder has the same name by the rules, and it is what exists when they are not followed.
        let name = folder.file_name()?.to_str().filter(|name| !name.contains(char::is_whitespace))?.to_string();
        let description = field(header, "description").filter(|text| !text.is_empty())?;
        Some(Self { name, description, folder })
    }

    /// The instructions, with where the other files are.
    pub fn instructions(&self) -> Result<String, String> {
        let text = fs::read_to_string(self.folder.join("SKILL.md")).map_err(|error| error.to_string())?;
        let body = split(&text).map_or(text.as_str(), |(_, body)| body);
        let mut answer = shorten(body, SIZE);
        let files = self.files();
        if !files.is_empty() {
            answer += &format!("\n\nThis skill is in {}. Its other files:", self.folder.display());
            files.iter().take(LISTED).for_each(|file| answer += &format!("\n- {file}"));
            if files.len() > LISTED {
                answer += &format!("\n- and {} more", files.len() - LISTED);
            }
            answer += &format!("\nRead one with load_extra, as in \"{}/{}\".", self.name, files[0]);
        }
        Ok(answer)
    }

    /// One of its other files.
    pub fn file(&self, path: &str) -> Result<String, String> {
        let missing = || format!("the skill '{}' has no file '{path}'. It has: {}", self.name, self.files().join(", "));
        let real = dunce::canonicalize(self.folder.join(path)).map_err(|_| missing())?;
        if !real.starts_with(&self.folder) || !real.is_file() {
            return Err(missing());
        }
        let text = fs::read(real).map_err(|error| error.to_string())?;
        String::from_utf8(text).map(|text| shorten(&text, SIZE)).map_err(|_| format!("'{path}' is not a text file"))
    }

    fn files(&self) -> Vec<String> {
        ignore::WalkBuilder::new(&self.folder)
            .standard_filters(false)
            .max_depth(Some(4))
            .sort_by_file_name(|a, b| a.cmp(b))
            .build()
            .flatten()
            .filter(|entry| entry.file_type().is_some_and(|kind| kind.is_file()))
            .filter_map(|entry| {
                let path = entry.path().strip_prefix(&self.folder).ok()?;
                let parts: Vec<_> = path.iter().map(|part| part.to_string_lossy()).collect();
                let hidden = parts.iter().any(|part| part.starts_with('.') || part == "__pycache__");
                (!hidden && path != Path::new("SKILL.md")).then(|| parts.join("/"))
            })
            .take(200)
            .collect()
    }
}

/// The header between the two `---` lines, and the rest.
fn split(text: &str) -> Option<(&str, &str)> {
    let text = text.trim_start_matches('\u{feff}').trim_start();
    let rest = text.strip_prefix("---")?;
    let end = rest.match_indices("\n---").find(|(at, mark)| {
        let after = &rest[at + mark.len()..];
        after.is_empty() || after.starts_with(['\n', '\r', ' '])
    })?;
    let body = &rest[end.0 + 4..];
    Some((&rest[..end.0], body.split_once('\n').map_or("", |(_, body)| body)))
}

/// One text field of the header. This covers the ways that YAML writes a text, which is all a skill needs.
fn field(header: &str, name: &str) -> Option<String> {
    let mut lines = header.lines();
    let first = lines.find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))?.trim();
    // The next lines belong to it while they are indented.
    let more = lines.take_while(|line| line.starts_with([' ', '\t']) || line.trim().is_empty()).map(str::trim);
    let block = first.starts_with(['>', '|']);
    let text = (!block).then_some(first).into_iter().chain(more).collect::<Vec<_>>().join(" ");
    let text = text.trim();
    if block {
        return Some(text.into());
    }
    if let Some(quoted) = text.strip_prefix('"').and_then(|text| text.strip_suffix('"')) {
        return Some(quoted.replace("\\\"", "\"").replace("\\n", " "));
    }
    if let Some(quoted) = text.strip_prefix('\'').and_then(|text| text.strip_suffix('\'')) {
        return Some(quoted.replace("''", "'"));
    }
    Some(text.split(" #").next().unwrap_or(text).trim().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill(place: &Path, name: &str, text: &str) {
        fs::create_dir_all(place.join(name)).unwrap();
        fs::write(place.join(name).join("SKILL.md"), text).unwrap();
    }

    #[test]
    fn descriptions_are_read_in_every_way_yaml_writes_them() {
        for (written, read) in [
            ("description: Fills forms: all # note", "Fills forms: all"),
            ("description: \"Says \\\"hi\\\"\"", "Says \"hi\""),
            ("description: 'It''s here'", "It's here"),
            ("description: >-\n  one\n  two\nlicense: MIT", "one two"),
            ("description: one\n  two", "one two"),
        ] {
            assert_eq!(field(&format!("name: x\n{written}\n"), "description").as_deref(), Some(read), "{written}");
        }
    }

    #[test]
    fn the_first_place_wins_and_files_stay_inside() {
        let base = tempfile::tempdir().unwrap();
        let places = [base.path().join("project"), base.path().join("person")];
        skill(&places[0], "pdf", "---\nname: pdf\ndescription: Mine\n---\nRead forms.md\n");
        skill(&places[1], "pdf", "---\nname: pdf\ndescription: Other\n---\n");
        skill(&places[1], "csv", "---\r\nname: csv\r\ndescription: Tables\r\n---\r\nBody");
        skill(&places[1], "broken", "no header");
        fs::write(places[0].join("pdf/forms.md"), "the form").unwrap();
        fs::write(base.path().join("secret"), "x").unwrap();

        let found = find(&places);
        let names: Vec<_> = found.iter().map(|skill| (skill.name.as_str(), skill.description.as_str())).collect();
        assert_eq!(names, [("pdf", "Mine"), ("csv", "Tables")]);
        let instructions = found[0].instructions().unwrap();
        assert!(instructions.starts_with("Read forms.md") && instructions.contains("\"pdf/forms.md\""));
        assert_eq!(found[0].file("forms.md").unwrap(), "the form");
        assert!(found[0].file("../../secret").is_err());
        assert_eq!(found[1].instructions().unwrap(), "Body");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_cannot_bring_a_skill_from_outside() {
        let base = tempfile::tempdir().unwrap();
        let place = base.path().join("project");
        fs::create_dir(&place).unwrap();
        skill(base.path(), "far", "---\ndescription: Far\n---\n");
        std::os::unix::fs::symlink(base.path().join("far"), place.join("far")).unwrap();
        assert!(find(&[place]).is_empty());
    }
}

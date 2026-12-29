//! Writes a conversation to a Markdown file, to keep or to send to someone.

use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

use directories::UserDirs;
use serde_json::Value;

use crate::sessions::Session;
use crate::tui::app::RAN;

/// In the documents folder, and not in the project, where git would see it.
pub fn save(session: &Session, project: &str) -> io::Result<PathBuf> {
    let folders = UserDirs::new().ok_or(ErrorKind::NotFound)?;
    let folder = folders.document_dir().filter(|folder| folder.is_dir()).unwrap_or(folders.home_dir());
    save_in(folder, session, project)
}

fn save_in(folder: &Path, session: &Session, project: &str) -> io::Result<PathBuf> {
    fs::create_dir_all(folder)?;
    let name = file_name(&format!("{project} {}", session.title));
    for copy in 1.. {
        let path = folder.join(if copy == 1 { format!("{name}.md") } else { format!("{name}-{copy}.md") });
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => return file.write_all(markdown(session, project).as_bytes()).map(|()| path),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    unreachable!()
}

/// Only letters and numbers, which every system accepts.
fn file_name(title: &str) -> String {
    let words = title.split(|letter: char| !letter.is_alphanumeric()).filter(|word| !word.is_empty());
    let name = words.collect::<Vec<_>>().join("-").to_lowercase();
    format!("kern-{}", name.chars().take(60).collect::<String>().trim_end_matches('-'))
}

fn markdown(session: &Session, project: &str) -> String {
    let mut text = format!("# {}\n\n{project}\n", session.title);
    for turn in &session.turns {
        let (said, ran) = turn.question.split_once(RAN).unwrap_or((&turn.question, ""));
        // A quote, so that a title or a list of the person does not mix with the answers.
        let said: Vec<String> = said.trim().lines().map(|line| format!("> {line}").trim_end().into()).collect();
        text += &format!("\n---\n\n{}\n\n", said.join("\n"));
        if !ran.trim().is_empty() {
            text += &format!("{}\n\n", block(ran.strip_suffix("\n]").unwrap_or(ran)));
        }
        for step in &turn.steps {
            let arguments: Value = serde_json::from_str(&step.arguments).unwrap_or_default();
            let target = ["command", "pattern", "path", "action", "message", "name", "query", "url"]
                .iter()
                .find_map(|key| arguments[key].as_str())
                .unwrap_or_default();
            let target = target.lines().next().unwrap_or_default();
            text += format!("- {} {target}", step.tool).trim_end();
            text.push('\n');
        }
        if !turn.steps.is_empty() {
            text.push('\n');
        }
        text += turn.answer.trim();
        text.push('\n');
    }
    text
}

/// A block of code whose fence is longer than any inside it.
fn block(text: &str) -> String {
    let longest = text.split(|letter| letter != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    format!("{fence}\n{}\n{fence}", text.trim())
}

#[cfg(test)]
mod tests {
    use kern_core::{Exchange, Step};

    use super::*;

    #[test]
    fn a_conversation_becomes_a_file_and_never_takes_the_place_of_another() {
        let folder = tempfile::tempdir().unwrap();
        let steps =
            vec![Step { tool: "read_file".into(), arguments: r#"{"path":"a.py"}"#.into(), result: "segredo".into() }];
        let question = format!("Corrige:\n# isso{RAN}\n$ echo ```\n]");
        let mut session = Session::new("Corrige: isso/aquilo?");
        session.turns =
            vec![Exchange { question, steps, answer: "Pronto.\n".into() }, Exchange::new("e agora?", "Nada.")];
        let first = save_in(folder.path(), &session, "loja").unwrap();
        assert_eq!(first.file_name().unwrap(), "kern-loja-corrige-isso-aquilo.md");
        let second = save_in(folder.path(), &session, "loja").unwrap();
        assert_eq!(second.file_name().unwrap(), "kern-loja-corrige-isso-aquilo-2.md");
        assert_eq!(
            fs::read_to_string(first).unwrap(),
            "# Corrige: isso/aquilo?\n\nloja\n\n---\n\n> Corrige:\n> # isso\n\n````\n$ echo ```\n````\n\n- read_file a.py\n\nPronto.\n\n---\n\n> e agora?\n\nNada.\n"
        );
    }
}

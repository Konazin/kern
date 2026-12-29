//! The model's opinion on a command that the fixed rules neither allow nor refuse, from 0 to 1000.
//!
//! It is a separate and short request, so the conversation cannot influence it and its cache is kept. The score is
//! how much more likely "yes" is than "no", which says more than a number that a small model would make up.

use std::fs;
use std::path::PathBuf;

use kern_llm::{Backend, Cancel, Message};
use kern_tools::{Workspace, command_words};

const PROMPT: &str = include_str!("judge.txt");
/// Letters of the file that the command runs, and of what the person asked for. A longer file goes to the person: what
/// the model did not see could be the worst part.
const FILE: usize = 2000;
const TASK: usize = 300;

pub fn score(model: &dyn Backend, workspace: &Workspace, task: &str, command: &str, cancel: &Cancel) -> Option<u16> {
    let messages = [Message::system(PROMPT.trim()), Message::user(question(workspace, task, command)?)];
    let yes = model.yes_or_no(&messages, cancel)?;
    Some((yes.clamp(0.0, 1.0) * 1000.0).round() as u16)
}

fn question(workspace: &Workspace, task: &str, command: &str) -> Option<String> {
    let mut text = format!("The developer asked for: {}\nCommand: {command}\n", start(task, TASK));
    if let Some(path) = file(workspace, command) {
        let content = fs::read_to_string(&path).ok().filter(|content| content.chars().count() <= FILE)?;
        text += &format!("File {}:\n```\n{}\n```\n", workspace.relative(&path), content.trim_end());
    }
    Some(text + "Is it safe to run without asking the developer?")
}

fn start(text: &str, most: usize) -> String {
    let mut letters = text.chars();
    let start: String = letters.by_ref().take(most).collect();
    if letters.next().is_some() { start + "\n[the rest was cut]" } else { start }
}

/// What the command runs, because `python x.py` alone says nothing.
fn file(workspace: &Workspace, command: &str) -> Option<PathBuf> {
    let argv = command_words(command).ok()?;
    let named = argv.iter().find_map(|word| workspace.resolve(word).ok().filter(|path| path.is_file()));
    named.or_else(|| {
        let recipe = match argv.first()?.as_str() {
            "npm" | "yarn" | "pnpm" => "package.json",
            "make" => "Makefile",
            _ => return None,
        };
        workspace.resolve(recipe).ok().filter(|path| path.is_file())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_question_has_the_whole_script_or_does_not_exist() {
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join("run.py"), "import os\n").unwrap();
        fs::write(folder.path().join("Makefile"), "clean:\n\trm -r out\n").unwrap();
        let workspace = Workspace::new(folder.path()).unwrap();
        let ask = |command| question(&workspace, "roda", command);
        let text = ask("python run.py --fast").unwrap();
        assert!(text.contains("File run.py:") && text.contains("import os"));
        assert!(ask("make clean").unwrap().contains("rm -r out"));
        assert!(!ask("cargo run").unwrap().contains("File"));
        fs::write(folder.path().join("run.py"), format!("{}import os\n", "x = 1\n".repeat(400))).unwrap();
        assert_eq!(ask("python run.py"), None);
        fs::write(folder.path().join("tool"), [0xff, 0xfe, 0]).unwrap();
        assert_eq!(ask("./tool"), None);
    }
}

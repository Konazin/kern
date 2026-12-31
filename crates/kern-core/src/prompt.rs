//! The system prompt: fixed rules plus only what changes from project to project.

use std::fs;

use kern_tools::{Access, Workspace, checks};

pub const DEFAULT_PROMPT: &str = "\
You are Kern, a coding agent working in the user's project on their computer.

How to work:
1. Read before you answer or edit. Never guess file contents, names or test results.
2. For a bug, run the failing test first and find the cause. Fix the cause, not the symptom.
3. Make the smallest edit that solves the request. Do not change tests to make them pass unless asked.
4. After editing, run the related tests. If they fail, fix the code and run them again.
5. Act through tools. Do not print commands or whole files for the user to apply.

The app asks for approval when it is needed, so call the tool directly instead of asking in text.

When you finish, reply in the user's language in at most four sentences: what changed and what the tests showed. If you did not test it, say so.";

/// Experimental treatment B/D. The original remains the default and control.
const V2_PROMPT: &str = "\
You are Kern, an AI software engineering agent running inside a coding agent harness. Help the user accomplish their goals using the available tools.

# Harness
- Use tools to carry out requested changes; explain rather than act when the user only requests information.
- The harness handles approvals. Respect denied actions, use previous results, and change approach after failures.

# Working in codebases
- Inspect relevant code and project conventions before making changes. Do not invent file contents or results.
- Prefer simple, correct solutions and targeted changes. Preserve unrelated behavior, existing user work, and the intent of tests.
- For bugs, reproduce the failure when practical and address the root cause.
- Verify changes with relevant checks. Fix failures caused by your changes; report unrelated or unresolved failures honestly.
- Finish when the requested outcome is satisfied; avoid unnecessary refactoring.

# Communication
- Use the user's language and clear file paths when relevant.
- Be concise but include changes, actual verification results and remaining issues. Never claim work or tests that did not occur.";

const PLANNING: &str = "\
This session is read-only: you can look at the project but not change it. Reply with the answer, or with a short plan of the changes you would make.";

const INSTRUCTION_FILES: [&str; 3] = ["KERN.md", "AGENTS.md", "CLAUDE.md"];
/// A long file would take the place of the code in a small window.
const INSTRUCTION_CHARS: usize = 2000;

/// How to check the project. Small models otherwise guess one command after another.
pub fn how_to_check(workspace: &Workspace) -> String {
    let checks = checks(workspace);
    let say = |check: &kern_tools::Check| match check.builds {
        false => format!(" Run the tests with exactly `{}`.", check.command),
        true => format!(" There are no tests; compile with exactly `{}`.", check.command),
    };
    checks.iter().map(say).collect()
}

/// `about` is how to talk to this person.
pub fn build(base: &str, workspace: &Workspace, access: Access, check: &str, about: &str) -> String {
    let mut prompt = format!("{base}\n\nOperating system: {}.", system_name());
    prompt += check;
    if access == Access::Read {
        prompt += "\n\n";
        prompt += PLANNING;
    }
    if let Some((name, text)) = instructions(workspace) {
        prompt += &format!("\n\nProject instructions from {name}:\n{text}");
    }
    if !about.is_empty() {
        prompt += &format!("\n\n{about}");
    }
    prompt
}

/// V2's contextual prompt: checks are hints, never offered in read-only sessions.
pub fn build_v2(workspace: &Workspace, access: Access, about: &str) -> String {
    let mut prompt = format!("{V2_PROMPT}\n\n# Environment\nOperating system: {}.", system_name());
    if access == Access::Read {
        prompt +=
            "\nThis session is read-only. Inspect and explain or propose a plan; do not modify files or run commands.";
    } else {
        for check in checks(workspace) {
            let kind = if check.builds { "Detected build command" } else { "Detected test command" };
            prompt += &format!("\n{kind}: `{}`.", check.command);
        }
    }
    if let Some((name, text)) = instructions(workspace) {
        prompt += &format!("\n\n# Project instructions ({name})\n{text}");
        if text.ends_with("[shortened]") {
            prompt += &format!("\nRead relevant omitted sections of {name} when needed.");
        }
    }
    if !about.is_empty() {
        prompt += &format!("\n\n{about}");
    }
    prompt
}

fn system_name() -> &'static str {
    match std::env::consts::OS {
        "windows" => "Windows",
        "android" => "Android",
        "linux" => "Linux",
        other => other,
    }
}

/// The file where the instructions of this project are, or would be, and whether it is there. Another one would hide it.
pub fn instruction_file(root: &std::path::Path) -> (&'static str, bool) {
    let there = INSTRUCTION_FILES.into_iter().find(|name| root.join(name).is_file());
    (there.unwrap_or(INSTRUCTION_FILES[0]), there.is_some())
}

/// The first instructions file found. It guides the model but cannot approve anything.
fn instructions(workspace: &Workspace) -> Option<(&'static str, String)> {
    INSTRUCTION_FILES.iter().find_map(|name| {
        let path = workspace.root().join(name);
        if !path.symlink_metadata().ok()?.is_file() {
            return None; // a link could point outside the project
        }
        let bytes = fs::read(path).ok()?;
        let text = String::from_utf8_lossy(&bytes);
        let text = text.trim();
        let mut short: String = text.chars().take(INSTRUCTION_CHARS).collect();
        if short.len() < text.len() {
            // End on a whole line, so no rule is cut in half.
            short.truncate(short.rfind('\n').unwrap_or(short.len()));
            short += "\n[shortened]";
        }
        (!text.is_empty()).then_some((*name, short))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v2_read_only_never_suggests_execution() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(directory.path().join("Cargo.toml"), "[package]\nname = \"fixture\"").unwrap();
        fs::write(directory.path().join("AGENTS.md"), "Use the project conventions.").unwrap();
        let workspace = Workspace::new(directory.path()).unwrap();
        let read = build_v2(&workspace, Access::Read, "");
        let full = build_v2(&workspace, Access::Full, "");
        assert!(read.contains("do not modify files or run commands"));
        assert!(!read.contains("Detected test command"));
        assert!(full.contains("Detected test command"));
        assert!(full.contains("Use the project conventions."));
        assert!(read.contains("Use the project conventions."));
    }
}

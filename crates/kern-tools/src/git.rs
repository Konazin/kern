//! Git with a fixed command line. A repository can ask git to run programs (hooks, pagers, diff drivers),
//! so reading always switches those off.

use std::time::Duration;

use kern_llm::Cancel;

use crate::process::{self, Limits, Output, Place};
use crate::secrets::names_secret;
use crate::workspace::Workspace;

/// Options placed before the action; they win over the repository's own config.
const HARDENED: [&str; 8] = [
    "--no-pager",
    "--no-optional-locks",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "core.quotepath=false",
    "-c",
    "color.ui=never",
];
const NO_HOOKS: [&str; 2] = ["-c", if cfg!(windows) { "core.hooksPath=NUL" } else { "core.hooksPath=/dev/null" }];
const READ_FLAGS: [&str; 2] = ["--no-ext-diff", "--no-textconv"];
const ENVIRONMENT: [(&str, &str); 3] =
    [("GIT_TERMINAL_PROMPT", "0"), ("GIT_OPTIONAL_LOCKS", "0"), ("LC_ALL", "C.UTF-8")];

fn run(workspace: &Workspace, args: &[&str], hooks: bool, timeout: u64) -> Result<Output, String> {
    run_up_to(6000, workspace, args, hooks, timeout)
}

fn run_up_to(output: usize, workspace: &Workspace, args: &[&str], hooks: bool, timeout: u64) -> Result<Output, String> {
    let mut argv = vec!["git"];
    argv.extend(HARDENED);
    if !hooks {
        argv.extend(NO_HOOKS);
    }
    argv.extend(args);
    let argv: Vec<String> = argv.into_iter().map(String::from).collect();
    let limits = Limits { timeout: Duration::from_secs(timeout), output };
    process::run(&argv, workspace.root(), &Place::Free, &ENVIRONMENT, &limits, &Cancel::default())
        .map_err(|e| e.to_string())
}

/// Where a repository stands. The counts are of files, and of commits for `ahead` and `behind`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RepositoryState {
    /// Or the start of the commit, when no branch is checked out.
    pub branch: String,
    pub has_commits: bool,
    pub conflicts: usize,
    pub staged: usize,
    /// Not staged, with new files.
    pub changed: usize,
    /// Commits that the other side does not have, as of the last fetch.
    pub ahead: usize,
    pub behind: usize,
}

/// `None` outside a repository; an error when git took too long to say.
pub fn repository_state(workspace: &Workspace) -> Result<Option<RepositoryState>, String> {
    let args = ["status", "--porcelain=v2", "--branch", "--ignore-submodules=dirty"];
    // Large, because a cut in the middle would make the counts wrong.
    match run_up_to(4_000_000, workspace, &args, false, 10) {
        Ok(output) if output.success() => Ok(Some(parse_state(&output.text))),
        Ok(output) if output.timed_out => Err("git took too long".into()),
        _ => Ok(None),
    }
}

fn parse_state(text: &str) -> RepositoryState {
    let mut state = RepositoryState::default();
    let mut commit = "";
    for line in text.lines() {
        let (kind, rest) = line.split_once(' ').unwrap_or((line, ""));
        match kind {
            "#" => match rest.split_once(' ') {
                Some(("branch.oid", oid)) => {
                    state.has_commits = oid != "(initial)";
                    commit = oid.get(..7).unwrap_or(oid);
                }
                Some(("branch.head", "(detached)")) => state.branch = commit.into(),
                Some(("branch.head", name)) => state.branch = name.into(),
                Some(("branch.ab", counts)) => {
                    let mut counts = counts.split(' ').map(|count| count[1..].parse().unwrap_or(0));
                    state.ahead = counts.next().unwrap_or(0);
                    state.behind = counts.next().unwrap_or(0);
                }
                _ => {}
            },
            "1" | "2" => {
                state.staged += usize::from(!rest.starts_with('.'));
                state.changed += usize::from(rest.as_bytes().get(1) != Some(&b'.'));
            }
            "u" => state.conflicts += 1,
            "?" => state.changed += 1,
            _ => {}
        }
    }
    state
}

/// Applies the same protection to a git command the model wrote for `run_command`.
pub fn harden(argv: &mut Vec<String>) {
    if argv.get(1).is_some_and(|action| ["diff", "show", "log"].contains(&action.as_str())) {
        argv.splice(2..2, READ_FLAGS.map(String::from));
    }
    argv.splice(1..1, HARDENED.map(String::from));
}

pub fn is_repository(workspace: &Workspace) -> bool {
    run(workspace, &["rev-parse", "--is-inside-work-tree"], false, 5).is_ok_and(|o| o.success() && o.text == "true")
}

pub fn read(workspace: &Workspace, action: &str, path: &str, staged: bool, limit: usize) -> Result<String, String> {
    let path = workspace.relative(&workspace.resolve(workspace.real_path(path))?);
    let count = limit.to_string();
    let mut args = match action {
        "status" => vec!["status", "--short", "--branch"],
        "diff" if staged => [&["diff", "--cached"], &READ_FLAGS[..]].concat(),
        "diff" => [&["diff"], &READ_FLAGS[..]].concat(),
        "log" => [&["log"], &READ_FLAGS[..], &["--oneline", "-n", &count]].concat(),
        _ => return Err(format!("unknown action '{action}'; use status, diff or log")),
    };
    // `git log -- .` would hide commits without files, so the whole project needs no path.
    if path != "." {
        args.extend(["--", &path]);
    }
    let output = run(workspace, &args, false, 20)?;
    if !output.success() {
        return Err(format!("git {action} failed: {}", output.text));
    }
    if !output.text.is_empty() {
        return Ok(output.text);
    }
    Ok(if action == "log" { "No commits." } else { "No changes." }.into())
}

/// Checks a commit request and returns its paths with a summary for the person to approve.
pub fn prepare(workspace: &Workspace, message: &str, paths: &[String]) -> Result<(Vec<String>, String), String> {
    if message.trim().is_empty() {
        return Err("the commit message is empty".into());
    }
    if paths.is_empty() {
        return Err("list the files to commit; nothing is staged on its own".into());
    }
    let mut files = Vec::new();
    for path in paths {
        let file = workspace.relative(&workspace.resolve(workspace.real_path(path))?);
        if file == "." {
            return Err("list the files to commit, not the whole project".into());
        }
        if names_secret(&file) {
            return Err(format!("'{file}' may keep passwords, so it does not go in a commit; leave it out"));
        }
        if !files.contains(&file) {
            files.push(file);
        }
    }
    let names: Vec<&str> = files.iter().map(String::as_str).collect();
    let status = run(workspace, &[&["status", "--short", "--"], &names[..]].concat(), false, 20)?;
    if !status.success() {
        return Err(format!("git status failed: {}", status.text));
    }
    if status.text.is_empty() {
        return Err("none of these files has changes".into());
    }
    Ok((files, status.text))
}

/// Commits exactly `files`; anything else already staged stays staged. The project's own hooks run.
pub fn commit(workspace: &Workspace, message: &str, files: &[String]) -> Result<String, String> {
    let names: Vec<&str> = files.iter().map(String::as_str).collect();
    let added = run(workspace, &[&["add", "--"], &names[..]].concat(), true, 60)?;
    if !added.success() {
        return Err(format!("git add failed: {}", added.text));
    }
    let done = run(workspace, &[&["commit", "--only", "-m", message, "--"], &names[..]].concat(), true, 300)?;
    if done.success() {
        Ok(format!("Committed.\n{}", done.text))
    } else {
        Err(format!("git commit failed: {}", done.text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_each_kind_of_change() {
        let text = "\
# branch.oid 1234567890abcdef
# branch.head main
# branch.upstream origin/main
# branch.ab +2 -1
1 .M N... 100644 100644 100644 a a a.py
1 M. N... 100644 100644 100644 a a b.py
2 RM N... 100644 100644 100644 a a R100 d.py\tc.py
u UU N... 100644 100644 100644 100644 a a a e.py
? new.py";
        let state = parse_state(text);
        let expected = RepositoryState {
            branch: "main".into(),
            has_commits: true,
            conflicts: 1,
            staged: 2,
            changed: 3,
            ahead: 2,
            behind: 1,
        };
        assert_eq!(state, expected);
    }

    #[test]
    fn knows_a_repository_without_commits_and_a_loose_commit() {
        let new = parse_state("# branch.oid (initial)\n# branch.head main");
        assert_eq!((new.has_commits, new.branch.as_str()), (false, "main"));
        let loose = parse_state("# branch.oid 1234567890abcdef\n# branch.head (detached)");
        assert_eq!((loose.has_commits, loose.branch.as_str()), (true, "1234567"));
    }
}

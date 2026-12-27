//! Permissions for runs without a person: everything is decided beforehand by the flags.

use std::path::Path;
use std::sync::Mutex;

use clap::ValueEnum;
use kern_tools::{Approval, Approver, Decision, Workspace, checks, command_words, is_project_code, is_safe};

use crate::language::Texts;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum)]
pub enum Commands {
    #[default]
    None,
    Auto,
}

pub struct Rules {
    pub workspace: Workspace,
    pub write: bool,
    /// When not empty, only these files may change.
    pub only: Vec<String>,
    pub commands: Commands,
    pub allowed: Vec<String>,
    /// From outside Kern.
    pub tools: Vec<String>,
    pub commit: bool,
    /// Commands run in the sandbox and without internet.
    pub held: bool,
    pub denied: Mutex<Vec<Approval>>,
}

impl Rules {
    /// Named on the command line, one by one.
    fn listed(&self, command: &str) -> bool {
        let Ok(argv) = command_words(command) else { return false };
        self.allowed.iter().any(|c| command_words(c).is_ok_and(|c| same_command(&c, &argv)))
    }

    fn command(&self, command: &str) -> bool {
        let Ok(argv) = command_words(command) else { return false };
        // Whoever may change any file may also write a test, and that runs.
        let code = || self.held && self.write && self.only.is_empty() && is_project_code(&argv, &self.workspace);
        self.listed(command) || (self.commands == Commands::Auto && (is_safe(&argv, &self.workspace) || code()))
    }
}

/// `python` and `python3` count as the same program, since each system has a different one.
fn same_command(a: &[String], b: &[String]) -> bool {
    let program = |argv: &[String]| argv.first().map(|name| name.replace("python3", "python"));
    let rest = |argv: &[String]| argv.iter().skip(1).filter(|a| *a != "-v").cloned().collect::<Vec<_>>();
    program(a) == program(b) && rest(a) == rest(b)
}

/// A refused request in a few words.
pub fn describe(request: &Approval, texts: &Texts) -> String {
    match request {
        Approval::Write { path, .. } => (texts.denied_edit)(path),
        Approval::Command { command } => (texts.denied_run)(command),
        Approval::Internet { command } => (texts.denied_internet)(command),
        Approval::Verify { command, .. } => (texts.denied_test)(command),
        Approval::External { source, tool, .. } => (texts.denied_tool)(tool, source),
        Approval::Commit { message, .. } => format!("commit: {message}"),
    }
}

impl Approver for Rules {
    fn approve(&self, request: &Approval) -> Decision {
        let allowed = match request {
            Approval::Write { path, .. } => {
                let listed = self.only.is_empty() || self.only.iter().any(|file| Path::new(file) == Path::new(path));
                self.write && listed
            }
            Approval::Verify { held: true, .. } if self.commands == Commands::Auto => true,
            Approval::Command { command } | Approval::Verify { command, .. } => self.command(command),
            Approval::Internet { command } => self.listed(command),
            Approval::External { tool, .. } => self.tools.contains(tool),
            Approval::Commit { .. } => self.commit,
        };
        if !allowed {
            self.denied.lock().unwrap().push(request.clone());
        }
        match request {
            // Without another way out, a small model only tries more commands.
            Approval::Command { .. } if !allowed && self.commands == Commands::Auto => {
                let check = checks(&self.workspace).first().map(|check| format!(", such as `{}`", check.command));
                Decision::No {
                    reason: Some(format!(
                        "nobody is here to approve other commands. Use the tools, commands that only read the project, \
                         or its tests{}",
                        check.unwrap_or_default()
                    )),
                }
            }
            _ => allowed.into(),
        }
    }
}

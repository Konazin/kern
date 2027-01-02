//! The project tools. Every decision about what may run is made here, by code, never by the model.

mod command;
mod external;
mod extras;
mod files;
mod git;
mod journal;
mod leftovers;
mod mcp;
mod policy;
mod process;
mod python;
mod sandbox;
mod schema;
mod secrets;
mod skills;
mod toolbox;
mod verify;
mod workspace;

pub use command::parse as command_words;
pub use external::ExternalTool;
pub use extras::{Extra, Extras, Sources};
pub use files::split_diff;
pub use git::{RepositoryState, repository_state};
pub use journal::{Journal, Moment, UndoReport};
pub use mcp::ServerConfig;
pub use policy::{Reach, can_be_judged, is_project_code, is_safe, needs_person, reach};
pub use process::{Limits, Output, run_for_person, shorten};
pub use sandbox::{Sandbox, available as sandbox_available};
pub use toolbox::{Access, Status, Summary, ToolResult, Toolbox};
pub use verify::{Check, Verification, checks};
pub use workspace::Workspace;

/// Something the agent wants to do that needs a yes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Approval {
    Write {
        path: String,
        diff: String,
        new_file: bool,
    },
    Command {
        command: String,
    },
    /// The command ran without internet and seems to need it.
    Internet {
        command: String,
    },
    /// The project's own tests, run after an edit.
    Verify {
        command: String,
        /// It has no tests, so this only compiles it.
        builds: bool,
        /// It runs in the sandbox.
        held: bool,
    },
    Commit {
        message: String,
        paths: Vec<String>,
        summary: String,
    },
    /// A tool that came from outside Kern.
    External {
        source: String,
        tool: String,
        /// Formatted JSON.
        arguments: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    Yes,
    /// Yes to an edit, except these parts of its diff, counted from zero.
    Part {
        refused: Vec<usize>,
    },
    /// What the person said instead reaches the model.
    No {
        reason: Option<String>,
    },
}

impl From<bool> for Decision {
    fn from(yes: bool) -> Self {
        if yes { Self::Yes } else { Self::No { reason: None } }
    }
}

/// Answers approval requests. The CLI, the TUI and the app each bring their own.
pub trait Approver: Send + Sync {
    fn approve(&self, request: &Approval) -> Decision;
}

impl<F: Fn(&Approval) -> bool + Send + Sync> Approver for F {
    fn approve(&self, request: &Approval) -> Decision {
        self(request).into()
    }
}

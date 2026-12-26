use kern_tools::{Status, Summary, Verification};

/// What is happening, in order, for the interface to show.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The prompt is ready and the model is working on it.
    Thinking {
        context_used: usize,
        context_window: usize,
    },
    /// How much of the prompt the model has read, in percent.
    Read(u8),
    Text(String),
    /// More of the private reasoning.
    Thought(String),
    /// The model is writing a call, which only starts when it is whole.
    Drafting {
        /// Its place among the calls of this reply.
        call: usize,
        name: String,
        /// One argument and more of its text. Both are empty when the call begins.
        field: String,
        text: String,
    },
    /// The text shown since the last `Thinking` was not an answer; show this instead.
    TextReplaced(String),
    ToolStarted {
        name: String,
        target: String,
    },
    ToolFinished {
        name: String,
        target: String,
        status: Status,
        summary: Summary,
        seconds: f64,
    },
    /// The project's tests are running or, when it `builds`, it is being compiled.
    VerifyStarted {
        builds: bool,
    },
    VerifyFinished(Verification),
    /// There were tests, but they were not approved or could not start.
    VerifySkipped,
    /// This server of tools did not work, and why.
    ExtraFailed {
        name: String,
        error: String,
    },
    /// Older content was shortened to make room.
    Compacted {
        before: usize,
        after: usize,
    },
}

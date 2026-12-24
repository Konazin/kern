use kern_tools::{Status, Summary, Verification};

/// What is happening, in order, for the interface to show.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The prompt is ready and the model is working on it.
    Thinking {
        context_used: usize,
        context_window: usize,
    },
    Text(String),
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
    VerifyStarted,
    VerifyFinished(Verification),
    /// There were tests, but they were not approved or could not start.
    VerifySkipped,
    /// Tools from outside that take too much of the window, so the model does not know them.
    ToolsLeftOut(Vec<String>),
    /// Older content was shortened to make room.
    Compacted {
        before: usize,
        after: usize,
    },
}

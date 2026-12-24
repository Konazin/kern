//! One request at a time: ask the model, run the tools it calls, check the result, answer.

use std::collections::VecDeque;
use std::fmt;
use std::sync::{Arc, LazyLock};
use std::time::Instant;

use kern_llm::{Backend, Cancel, Message, Request, ToolCall, Turn, estimate_tokens, tool_calls_from_text};
use kern_tools::{Access, Status, Toolbox, Verification};
use regex::Regex;
use serde_json::Value;

use crate::budget::{self, Removed, one_line};
use crate::{DEFAULT_PROMPT, Event, prompt};

/// The same call with the same result this many times among the recent ones means the model is going in circles.
const REPEAT_LIMIT: usize = 3;
/// Calls remembered to notice that. Older results may have left the window, so reading them again is fair.
const RECENT_CALLS: usize = 8;
/// Warnings about it before giving up.
const WARNINGS: usize = 2;
const WARNING: &str = "\n\n[You already made this exact call and got this same result. Do not make it again. \
     Use what you have, or try something different: read another file, or make a different edit.]";
/// After this many refusals in a row the model is only bothering the person.
const REFUSALS: usize = 4;
/// Chances to fix the code after the project's tests fail.
const FIX_ATTEMPTS: usize = 2;
/// Kept free for differences between our count and the server's.
const MARGIN: usize = 128;
/// Share of the window that the names of skills and outside tools may take. A small model gets worse as the list grows.
const EXTRAS_PERCENT: usize = 10;
const LETTERS_PER_TOKEN: usize = 3;
const DEFAULT_WINDOW: usize = 4096;

#[derive(Clone, Debug)]
pub struct Config {
    pub prompt: String,
    pub max_output: usize,
    /// Off by default: in ZeroCoding's study, Qwen 3.5 9B solved 42 of 45 tasks without it and 27 with it.
    pub thinking: Option<bool>,
    pub max_rounds: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self { prompt: DEFAULT_PROMPT.into(), max_output: 2048, thinking: Some(false), max_rounds: 40 }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stats {
    pub llm_calls: usize,
    pub tool_calls: usize,
    pub tool_rounds: usize,
    pub tool_errors: usize,
    pub tool_denied: usize,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub verify_runs: usize,
    pub verify_failures: usize,
}

/// What happened during a request. It is kept even when the request fails, since files may have changed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub stats: Stats,
    pub files_changed: Vec<String>,
    /// Latest run of the project's tests, if any.
    pub verification: Option<Verification>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    Finished,
    RoundLimit,
    /// The model kept making the same calls, even after being told.
    Repeating,
    /// The person said no several times in a row.
    Refused,
    /// The answer reached the output limit and may be incomplete.
    CutOff,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub text: String,
    pub stop: Stop,
}

#[derive(Debug)]
pub enum Error {
    Cancelled,
    Model(kern_llm::Error),
    /// The model answered nothing, even after new attempts.
    Empty {
        cut_off: bool,
    },
    /// The request and the fixed instructions are larger than the window.
    TooLarge,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => write!(f, "cancelled"),
            Self::Model(error) => write!(f, "{error}"),
            Self::Empty { cut_off: true } => write!(f, "the model used its whole output limit without answering"),
            Self::Empty { cut_off: false } => write!(f, "the model returned an empty answer"),
            Self::TooLarge => write!(f, "the request does not fit the model's context window"),
        }
    }
}

impl std::error::Error for Error {}

impl From<kern_llm::Error> for Error {
    fn from(error: kern_llm::Error) -> Self {
        if matches!(error, kern_llm::Error::Cancelled) { Self::Cancelled } else { Self::Model(error) }
    }
}

type Listener<'a> = &'a mut dyn FnMut(Event);

/// Notices a model going in circles. It compares results too, so checking again after a change is fine.
#[derive(Default)]
struct Circles {
    recent: VecDeque<(String, String)>,
    warnings: usize,
}

impl Circles {
    /// Returns whether this call repeats earlier ones without anything new.
    fn repeated(&mut self, call: &ToolCall, done: &Done) -> bool {
        if done.changed {
            *self = Self::default();
            return false;
        }
        // Test runners print how long they took, which is never the same twice.
        static TIME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d+\.\d+ ?m?s").unwrap());
        let step = (format!("{} {:?}", call.name, call.arguments), TIME.replace_all(&done.text, "").into_owned());
        let repeated = self.recent.iter().filter(|old| **old == step).count() + 1 >= REPEAT_LIMIT;
        self.recent.push_back(step);
        if self.recent.len() > RECENT_CALLS {
            self.recent.pop_front();
        }
        if repeated {
            // Asking the person for the same thing over and over is worse than stopping.
            self.warnings += if done.status == Status::Denied { WARNINGS + 1 } else { 1 };
        }
        repeated
    }

    fn stuck(&self) -> bool {
        self.warnings > WARNINGS
    }
}

/// What a tool call left behind.
struct Done {
    /// For the model.
    text: String,
    status: Status,
    changed: bool,
}

pub struct Agent {
    backend: Arc<dyn Backend>,
    tools: Toolbox,
    config: Config,
    /// Finished requests. Tool results are left out: files may have changed since.
    history: Vec<(String, String)>,
    removed: Removed,
    report: Report,
}

impl Agent {
    pub fn new(backend: Arc<dyn Backend>, tools: Toolbox, config: Config) -> Self {
        Self { backend, tools, config, history: Vec::new(), removed: Removed::default(), report: Report::default() }
    }

    /// Details of the latest request, whether it worked or not.
    pub fn report(&self) -> &Report {
        &self.report
    }

    pub fn tools(&mut self) -> &mut Toolbox {
        &mut self.tools
    }

    /// Finished questions and answers, for saving the conversation.
    pub fn history(&self) -> &[(String, String)] {
        &self.history
    }

    /// Continues a saved conversation, or starts over with an empty list.
    pub fn set_history(&mut self, history: Vec<(String, String)>) {
        self.history = history;
        self.removed = Removed::default();
    }

    /// Shortens everything but the latest exchange. Returns false when there was nothing to gain.
    pub fn compact(&mut self) -> bool {
        let old = self.history.len().saturating_sub(1);
        let mut changed = false;
        for text in self.history[..old].iter_mut().flat_map(|(question, answer)| [question, answer]) {
            let short = one_line(text, 200);
            if short.len() < text.len() {
                *text = short;
                changed = true;
            }
        }
        if changed {
            self.removed = Removed::default(); // the short versions may fit again
        }
        changed
    }

    /// Answers one request. A cancelled or failed request leaves the conversation as it was.
    pub fn ask(&mut self, request: &str, cancel: &Cancel, listen: Listener) -> Result<Answer, Error> {
        self.report = Report::default();
        self.tools.begin(request);
        self.removed.next_request();
        let answer = self.work(request, cancel, listen)?;
        self.history.push((request.to_string(), answer.text.clone()));
        Ok(answer)
    }

    fn work(&mut self, request: &str, cancel: &Cancel, listen: Listener) -> Result<Answer, Error> {
        let system = prompt::build(&self.config.prompt, self.tools.workspace(), self.tools.access());
        for (name, error) in self.tools.extras().learn(cancel) {
            listen(Event::ExtraFailed { name, error });
        }
        let schemas = self.schemas();
        let mut current = vec![Message::user(request)];
        let mut thinking = self.config.thinking;
        let (mut empty, mut unchecked, mut refusals, mut circles) = (0, false, 0, Circles::default());
        loop {
            let mut turn = self.next_turn(&system, &mut current, &schemas, thinking, cancel, listen)?;
            if turn.tool_calls.is_empty()
                && let Some((text, calls)) = tool_calls_from_text(&turn.content)
            {
                listen(Event::TextReplaced(text.clone()));
                (turn.content, turn.tool_calls) = (text, calls);
            }

            if turn.is_empty() {
                // Usually the answer went into the private reasoning, or the window is nearly full.
                empty += 1;
                if empty > 2 {
                    return Err(Error::Empty { cut_off: turn.cut_off() });
                }
                thinking = Some(false);
                budget::shorten_old_results(&mut current);
                continue;
            }
            empty = 0;

            if turn.tool_calls.is_empty() {
                if unchecked && self.report.stats.verify_failures <= FIX_ATTEMPTS {
                    unchecked = false;
                    if let Some(failure) = self.verify(cancel, listen)?
                        && self.report.stats.verify_failures <= FIX_ATTEMPTS
                    {
                        current.push(Message::assistant(turn.content, &[]));
                        current.push(Message::user(failure));
                        continue;
                    }
                }
                let stop = if turn.cut_off() { Stop::CutOff } else { Stop::Finished };
                return Ok(Answer { text: turn.content.trim().to_string(), stop });
            }

            if self.report.stats.tool_rounds >= self.config.max_rounds {
                return self.wrap_up(Stop::RoundLimit, unchecked, &system, &mut current, &schemas, cancel, listen);
            }

            self.report.stats.tool_rounds += 1;
            current.push(Message::assistant(turn.content, &turn.tool_calls));
            for call in &turn.tool_calls {
                if cancel.is_cancelled() {
                    return Err(Error::Cancelled);
                }
                let mut done = self.run_tool(call, cancel, listen);
                unchecked |= done.changed;
                refusals = if done.status == Status::Denied { refusals + 1 } else { 0 };
                if circles.repeated(call, &done) {
                    done.text += WARNING;
                }
                current.push(Message::tool(call, done.text));
            }
            if refusals >= REFUSALS {
                return self.wrap_up(Stop::Refused, unchecked, &system, &mut current, &schemas, cancel, listen);
            }
            if circles.stuck() {
                return self.wrap_up(Stop::Repeating, unchecked, &system, &mut current, &schemas, cancel, listen);
            }
        }
    }

    /// Ends work that was cut short: checks what was edited and asks the model to say where it stopped,
    /// so the person never gets silence.
    #[allow(clippy::too_many_arguments)]
    fn wrap_up(
        &mut self,
        stop: Stop,
        unchecked: bool,
        system: &str,
        current: &mut Vec<Message>,
        schemas: &[Value],
        cancel: &Cancel,
        listen: Listener,
    ) -> Result<Answer, Error> {
        let mut request = String::from("Stop here and do not call any more tools.");
        if unchecked {
            self.verify(cancel, listen)?;
            if let Some(tests) = &self.report.verification {
                let state = if tests.ok { "pass" } else { "still fail" };
                request += &format!(" The project's tests {state} ({}).", tests.summary);
            }
        }
        request += " In at most four sentences, in the user's language, say what you changed, what is still missing \
                    and what you would try next.";
        current.push(Message::user(request));
        // The tools stay in the request: without them the server would have to read the whole prompt again.
        let text = match self.next_turn(system, current, schemas, Some(false), cancel, listen) {
            Ok(turn) => turn.content.trim().to_string(),
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            // The work is already done, so a failure here only costs the explanation.
            Err(_) => String::new(),
        };
        Ok(Answer { text, stop })
    }

    /// Kern's tools, plus the ones that reach the extras.
    fn schemas(&self) -> Vec<Value> {
        let window = self.backend.context_window().unwrap_or(DEFAULT_WINDOW);
        let mut schemas = self.tools.schemas();
        schemas.extend(self.tools.extra_schemas(window * EXTRAS_PERCENT / 100 * LETTERS_PER_TOKEN));
        schemas
    }

    /// Fits the conversation into the window and gets one reply, trying again once if the connection breaks.
    fn next_turn(
        &mut self,
        system: &str,
        current: &mut Vec<Message>,
        schemas: &[Value],
        thinking: Option<bool>,
        cancel: &Cancel,
        listen: Listener,
    ) -> Result<Turn, Error> {
        let backend = Arc::clone(&self.backend);
        let window = backend.context_window().unwrap_or(DEFAULT_WINDOW);
        // On a small window the project's code needs the room more than the answer does.
        let max_output = self.config.max_output.min(window / 4);
        let budget = window.saturating_sub(max_output + MARGIN);
        let count = |messages: &[Message]| {
            backend.count_prompt(messages, schemas).unwrap_or_else(|| estimate_tokens(messages, schemas) * 11 / 10)
        };
        let fitted =
            budget::fit(system, &self.history, current, &mut self.removed, budget, &count).ok_or(Error::TooLarge)?;
        if let Some(before) = fitted.before {
            listen(Event::Compacted { before, after: fitted.tokens });
        }
        let request = Request { messages: &fitted.messages, tools: schemas, max_tokens: max_output as u32, thinking };
        let mut retried = false;
        loop {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            listen(Event::Thinking { context_used: fitted.tokens, context_window: window });
            self.report.stats.llm_calls += 1;
            let mut streamed = false;
            let result = backend.chat(&request, cancel, &mut |text| {
                streamed = true;
                listen(Event::Text(text.to_string()));
            });
            match result {
                Ok(turn) => {
                    self.report.stats.prompt_tokens += turn.usage.prompt;
                    self.report.stats.completion_tokens += turn.usage.completion;
                    return Ok(turn);
                }
                // llama-server also answers 500 when it cannot read a tool call the model wrote badly.
                Err(kern_llm::Error::Broken(_) | kern_llm::Error::Server { status: 500.., .. }) if !retried => {
                    retried = true;
                    if streamed {
                        listen(Event::TextReplaced(String::new()));
                    }
                }
                Err(error) => return Err(error.into()),
            }
        }
    }

    fn run_tool(&mut self, call: &ToolCall, cancel: &Cancel, listen: Listener) -> Done {
        let target = target(call);
        listen(Event::ToolStarted { name: call.name.clone(), target: target.clone() });
        let started = Instant::now();
        let result = self.tools.run(call, cancel);
        let stats = &mut self.report.stats;
        stats.tool_calls += 1;
        match result.status {
            Status::Done => {}
            Status::Denied => stats.tool_denied += 1,
            Status::Failed => stats.tool_errors += 1,
        }
        let changed = result.changed.is_some();
        if let Some(file) = result.changed
            && !self.report.files_changed.contains(&file)
        {
            self.report.files_changed.push(file);
        }
        listen(Event::ToolFinished {
            name: call.name.clone(),
            target,
            status: result.status,
            summary: result.summary,
            seconds: started.elapsed().as_secs_f64(),
        });
        Done { text: result.text, status: result.status, changed }
    }

    /// Runs the project's tests and returns what to tell the model when they fail.
    fn verify(&mut self, cancel: &Cancel, listen: Listener) -> Result<Option<String>, Error> {
        if self.tools.access() == Access::Read || !self.tools.has_verification() {
            return Ok(None);
        }
        listen(Event::VerifyStarted);
        let outcome = self.tools.verify(cancel);
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let Some(outcome) = outcome else {
            listen(Event::VerifySkipped);
            return Ok(None);
        };
        self.report.stats.verify_runs += 1;
        listen(Event::VerifyFinished(outcome.clone()));
        let failure = (!outcome.ok).then(|| {
            self.report.stats.verify_failures += 1;
            format!(
                "The project's tests failed after your edit. `{}`: {}.\n{}\n\nFind the cause in the code and fix it. \
                 If this failure has nothing to do with the request, leave it and say so.",
                outcome.command, outcome.summary, outcome.output
            )
        });
        self.report.verification = Some(outcome);
        Ok(failure)
    }
}

/// Short description of what a call touches.
fn target(call: &ToolCall) -> String {
    let Ok(arguments) = &call.arguments else { return String::new() };
    let text = |key: &str| arguments.get(key).and_then(Value::as_str);
    let value = ["command", "pattern", "path", "action", "message", "name"].iter().find_map(|key| text(key));
    one_line(value.unwrap_or_default(), 90)
}

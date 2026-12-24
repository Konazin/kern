//! One request at a time: ask the model, run the tools it calls, check the result, answer.

use std::fmt;
use std::sync::Arc;
use std::time::Instant;

use kern_llm::{Backend, Cancel, Message, Request, ToolCall, Turn, estimate_tokens, tool_calls_from_text};
use kern_tools::{Access, Status, Toolbox, Verification};
use serde_json::Value;

use crate::budget::{self, one_line};
use crate::{DEFAULT_PROMPT, Event, prompt};

/// The same call with the same arguments this many times in a row means the model is stuck.
const REPEAT_LIMIT: usize = 3;
/// Chances to fix the code after the project's tests fail.
const FIX_ATTEMPTS: usize = 2;
/// Kept free for differences between our count and the server's.
const MARGIN: usize = 128;
/// Share of the window that tools from outside may take. A small model gets worse as the list grows.
const EXTERNAL_PERCENT: usize = 15;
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
    /// The model kept making the same call.
    Repeating,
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

pub struct Agent {
    backend: Arc<dyn Backend>,
    tools: Toolbox,
    config: Config,
    /// Finished requests. Tool results are left out: files may have changed since.
    history: Vec<(String, String)>,
    report: Report,
    /// Already told to the person.
    left_out: Vec<String>,
}

impl Agent {
    pub fn new(backend: Arc<dyn Backend>, tools: Toolbox, config: Config) -> Self {
        Self { backend, tools, config, history: Vec::new(), report: Report::default(), left_out: Vec::new() }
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
        changed
    }

    /// Answers one request. A cancelled or failed request leaves the conversation as it was.
    pub fn ask(&mut self, request: &str, cancel: &Cancel, listen: Listener) -> Result<Answer, Error> {
        self.report = Report::default();
        self.tools.begin(request);
        let answer = self.work(request, cancel, listen)?;
        self.history.push((request.to_string(), answer.text.clone()));
        Ok(answer)
    }

    fn work(&mut self, request: &str, cancel: &Cancel, listen: Listener) -> Result<Answer, Error> {
        let system = prompt::build(&self.config.prompt, self.tools.workspace(), self.tools.access());
        let schemas = self.schemas(listen);
        let mut current = vec![Message::user(request)];
        let mut thinking = self.config.thinking;
        let (mut empty, mut unchecked, mut last_calls, mut repeats) = (0, false, None, 0);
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

            let calls: Vec<_> = turn.tool_calls.iter().map(|c| (c.name.clone(), c.arguments.clone())).collect();
            repeats = if last_calls.as_ref() == Some(&calls) { repeats + 1 } else { 1 };
            last_calls = Some(calls);
            let stop = match () {
                () if repeats > REPEAT_LIMIT => Some(Stop::Repeating),
                () if self.report.stats.tool_rounds >= self.config.max_rounds => Some(Stop::RoundLimit),
                () => None,
            };
            if let Some(stop) = stop {
                return Ok(Answer { text: turn.content.trim().to_string(), stop });
            }

            self.report.stats.tool_rounds += 1;
            current.push(Message::assistant(turn.content, &turn.tool_calls));
            for call in &turn.tool_calls {
                if cancel.is_cancelled() {
                    return Err(Error::Cancelled);
                }
                let (text, changed) = self.run_tool(call, cancel, listen);
                unchecked |= changed;
                current.push(Message::tool(call, text));
            }
        }
    }

    /// Kern's tools, plus those from outside while they fit in their share of the window.
    fn schemas(&mut self, listen: Listener) -> Vec<Value> {
        let limit = self.backend.context_window().unwrap_or(DEFAULT_WINDOW) * EXTERNAL_PERCENT / 100;
        let (mut chosen, mut left_out) = (Vec::new(), Vec::new());
        for schema in self.tools.external_schemas() {
            chosen.push(schema);
            if estimate_tokens(&[], &chosen) > limit
                && let Some(schema) = chosen.pop()
            {
                left_out.extend(schema.pointer("/function/name").and_then(Value::as_str).map(String::from));
            }
        }
        if left_out != self.left_out {
            if !left_out.is_empty() {
                listen(Event::ToolsLeftOut(left_out.clone()));
            }
            self.left_out = left_out;
        }
        let mut schemas = self.tools.schemas();
        schemas.extend(chosen);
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
        let fitted = budget::fit(system, &self.history, current, budget, &count).ok_or(Error::TooLarge)?;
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

    /// Returns the text for the model and whether a file changed.
    fn run_tool(&mut self, call: &ToolCall, cancel: &Cancel, listen: Listener) -> (String, bool) {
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
        (result.text, changed)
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
    let value = ["command", "pattern", "path", "action", "message"].iter().find_map(|key| text(key));
    one_line(value.unwrap_or_default(), 90)
}

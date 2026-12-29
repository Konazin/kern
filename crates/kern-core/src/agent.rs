//! One request at a time: ask the model, run the tools it calls, check the result, answer.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Instant;
use std::{fmt, fs};

use kern_llm::{
    Backend, Cancel, Dial, Fields, Message, Piece, Request, Role, Thinking, ToolCall, Turn, estimate_tokens,
    tool_calls_from_text,
};
use kern_tools::{Access, Status, ToolResult, Toolbox, Verification};
use regex::Regex;
use serde_json::Value;

use crate::budget::{self, CUT_TEXT, Removed, one_line};
use crate::{DEFAULT_PROMPT, Event, Exchange, prompt};

/// The same call with the same result this many times among the recent ones means the model is going in circles.
const REPEAT_LIMIT: usize = 3;
/// Calls remembered to notice that. Older results may have left the window, so reading them again is fair.
const RECENT_CALLS: usize = 8;
/// The same, counting everything since the last new edit. With a full window a model forgets that it already looked, and
/// would go on until the limit of steps.
const EVER_LIMIT: usize = 6;
/// Warnings about it before giving up.
const WARNINGS: usize = 2;
const WARNING: &str = "\n\n[You already made this exact call and got this same result. Do not make it again. \
     Use what you have, or try something different: read another file, or make a different edit.]";
/// The same tests failing this many times, with other edits in between, mean that the idea behind the edits is wrong.
/// Then the model hears it and thinks before the next edit.
const SAME_FAILURE: usize = 4;
/// And after this many it is not going to find out.
const HOPELESS: usize = 12;
const RETHINK: &str = "\n\n[This already failed the same way before, after different edits, so the cause is not what you \
     thought. Do not patch the same lines again. Take one failing test, compare the value that it expects with what the \
     code gives, follow the code step by step until they part, and then write that whole function again.]";
/// Tools that only look. A request that used nothing else did not do anything.
const LOOKING: [&str; 5] = ["list_files", "search_files", "read_file", "git", "load_extra"];
const CLAIM_PROMPT: &str = include_str!("claim.txt");
/// How sure the model must be that an answer says it did something. Measured with Qwen3-VL 8B: claims gave 1.0, and
/// answers that only sound like one gave up to 0.98.
const CLAIM: f64 = 0.99;
/// Letters of the answer that are checked, because without a graphics card each hundred costs about a second.
const CLAIM_LETTERS: usize = 400;
const NOTHING_DONE: &str = "[You answered that this was done, but you used no tool for it, so nothing was \
     done. Do it now with the tools. If it was done in an earlier request, or you only want to explain, answer again \
     and say exactly that.]";
const TESTED_PROMPT: &str = include_str!("tested.txt");
/// The same for the result of tests. In 26 answers written for this, the ones that told one gave 0.72 or more and the
/// others up to 0.46 with Qwen3.5 2B; with the 4B, 0.98 and 0.28.
const TESTED: f64 = 0.6;
const NOT_TESTED: &str = "[Nothing ran in this request, neither tests nor code, so you cannot say what the tests show. \
     Run them now with run_command, or answer again without that. If you mean an earlier request, say so.]";
/// Shorter answers, like "Done.", may well be the same twice.
const SAME_ANSWER: usize = 80;
const COPIED: &str = "This text is only the short form of an older call. Write the whole text.";
const SAME: &str = "[You repeated your previous answer word for word. Read my message again and act on it.]";
/// After this many refusals in a row the model is only bothering the person.
const REFUSALS: usize = 4;
/// Chances to fix the code after the project's tests fail.
const FIX_ATTEMPTS: usize = 2;
/// Kept free for differences between our count and the server's.
const MARGIN: usize = 128;
/// Room that a reply always has. When there is more, it may use more, up to `Config::max_output`.
const LEAST_OUTPUT: usize = 2048;
/// Share of the window that the names of skills and outside tools may take. A small model gets worse as the list grows.
const EXTRAS_PERCENT: usize = 10;
const LETTERS_PER_TOKEN: usize = 3;
/// Even a request that goes well ends after this many times `max_rounds`, for whoever left it alone.
const LONGEST: usize = 10;
const DEFAULT_WINDOW: usize = 4096;

#[derive(Clone, Debug)]
pub struct Config {
    pub prompt: String,
    /// Longest reply, in tokens.
    pub max_output: usize,
    /// Off by default: in ZeroCoding's study, Qwen 3.5 9B solved 42 of 45 tasks without it and 27 with it.
    pub thinking: Dial,
    /// Rounds of tools in a row that may go by without a new change to a file.
    pub max_rounds: usize,
    /// Off, a request only ends when the model or the person ends it, or when it goes in circles.
    pub limited: Arc<AtomicBool>,
    /// How to talk to this person, shared by every conversation. Goes at the end of the prompt.
    pub about: Arc<Mutex<String>>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            prompt: DEFAULT_PROMPT.into(),
            max_output: 8192,
            thinking: Dial::default(),
            max_rounds: 40,
            limited: Arc::new(AtomicBool::new(true)),
            about: Arc::default(),
        }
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
    /// The model says it did something, but it used no tool for that, even after being told.
    NothingDone,
    /// The model talks about the result of tests, and nothing ran, even after being told.
    NotTested,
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
    ever: HashMap<(String, String), usize>,
    warnings: usize,
}

impl Circles {
    /// Returns whether this call repeats earlier ones without anything new.
    fn repeated(&mut self, call: &ToolCall, done: &Done, new_edit: bool) -> bool {
        // An edit made before only undoes another one, and nothing is new after it.
        if new_edit {
            *self = Self::default();
            return false;
        }
        // Test runners print how long they took, which is never the same twice.
        static TIME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d+\.\d+ ?m?s").unwrap());
        let step = (format!("{} {:?}", call.name, call.arguments), TIME.replace_all(&done.text, "").into_owned());
        let repeated = self.recent.iter().filter(|old| **old == step).count() + 1 >= REPEAT_LIMIT;
        let ever = self.ever.entry(step.clone()).or_default();
        *ever += 1;
        let repeated = repeated || *ever >= EVER_LIMIT;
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

/// What failed in the output of a command, without what changes from one run to the next. `None` when it went well.
fn failure(output: &str) -> Option<String> {
    static NAMES: LazyLock<Regex> = LazyLock::new(|| {
        let tests = r"(?:FAIL|ERROR|FAILED|--- FAIL):?\s+\S+.*|test \S+ \.\.\. FAILED|not ok .*";
        Regex::new(&format!(r"(?m)^\s*(?:{tests}|\[ERROR\] .*\]\s.*|error(?:\[\w+\])?: .*)$")).unwrap()
    });
    static NUMBERS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"0x[0-9a-f]+|\d+").unwrap());
    let (first, rest) = output.split_once('\n').unwrap_or((output, ""));
    if !first.starts_with("exit code ") || first == "exit code 0" {
        return None;
    }
    let mut names: Vec<&str> = NAMES.find_iter(rest).map(|name| name.as_str().trim()).collect();
    names.sort_unstable();
    names.dedup();
    let what = if names.is_empty() { rest.trim().into() } else { names.join("\n") };
    Some(NUMBERS.replace_all(&what, "").into_owned())
}

/// What a tool call left behind.
struct Done {
    /// For the model.
    text: String,
    status: Status,
    /// The file that is different now.
    changed: Option<String>,
}

pub struct Agent {
    backend: Arc<dyn Backend>,
    tools: Toolbox,
    config: Config,
    history: Vec<Exchange>,
    removed: Removed,
    /// Something left the conversation to make room for the latest reply.
    shortened: bool,
    report: Report,
    /// How to check the project, as the conversation began. If it changed when a project appears, the model would have
    /// to read everything again.
    check: Option<String>,
}

impl Agent {
    pub fn new(backend: Arc<dyn Backend>, tools: Toolbox, config: Config) -> Self {
        Self {
            backend,
            tools,
            config,
            history: Vec::new(),
            removed: Removed::default(),
            shortened: false,
            report: Report::default(),
            check: None,
        }
    }

    /// Details of the latest request, whether it worked or not.
    pub fn report(&self) -> &Report {
        &self.report
    }

    pub fn tools(&mut self) -> &mut Toolbox {
        &mut self.tools
    }

    /// Finished requests, for saving the conversation.
    pub fn history(&self) -> &[Exchange] {
        &self.history
    }

    /// Continues a saved conversation, or starts over with an empty list.
    pub fn set_history(&mut self, history: Vec<Exchange>) {
        self.history = history;
        self.removed = Removed::default();
        self.check = None;
    }

    /// Shortens everything but the latest exchange. Returns false when there was nothing to gain.
    pub fn compact(&mut self) -> bool {
        let old = self.history.len().saturating_sub(1);
        let mut changed = false;
        for text in self.history[..old].iter_mut().flat_map(|old| [&mut old.question, &mut old.answer]) {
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
        let mut current = vec![Message::user(request)];
        let answer = self.work(&mut current, cancel, listen)?;
        let mut finished = Exchange::finished(request, &current, &answer.text);
        if answer.stop == Stop::NothingDone {
            finished.mark_false();
        }
        self.history.push(finished);
        Ok(answer)
    }

    fn work(&mut self, current: &mut Vec<Message>, cancel: &Cancel, listen: Listener) -> Result<Answer, Error> {
        let workspace = self.tools.workspace();
        let check = self.check.get_or_insert_with(|| prompt::how_to_check(workspace));
        let about = self.config.about.lock().unwrap().clone();
        let system = prompt::build(&self.config.prompt, workspace, self.tools.access(), check, &about);
        for (name, error) in self.tools.extras().learn(cancel) {
            listen(Event::ExtraFailed { name, error });
        }
        let schemas = self.schemas();
        let mut thinking = self.config.thinking.get();
        let (mut empty, mut unchecked, mut refusals, mut circles) = (0, false, 0, Circles::default());
        let mut told_unfinished = false;
        // Every content that the files already had: going back to one of them is not progress.
        let (mut idle, mut contents) = (0, HashSet::new());
        let (mut acted, mut told_same, mut told_claim, mut must_act) = (false, false, false, false);
        let (mut ran, mut told_untested) = (false, false);
        // Each failure of the project, with how many times it came after an edit.
        let (mut failures, mut edited, mut rethink, mut hopeless) = (HashMap::new(), true, false, false);
        loop {
            let effort = if rethink { self.harder(thinking) } else { thinking };
            rethink = false;
            let mut turn = self.next_turn(&system, current, &schemas, effort, must_act, cancel, listen)?;
            // What left the conversation has to be read again, and once or twice that is not going in circles.
            if std::mem::take(&mut self.shortened) {
                circles.recent.clear();
            }
            must_act = false;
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
                thinking = self.quieter(thinking);
                budget::shorten_old_results(current);
                continue;
            }
            empty = 0;

            if turn.tool_calls.is_empty() {
                if let Some(file) = self.tools.unfinished().filter(|_| !told_unfinished) {
                    told_unfinished = true;
                    let more = format!(
                        "[{file} still misses its end. Call write_file with the same path and only the lines that \
                         come after what is already there. If it is already complete, just answer.]"
                    );
                    self.answer_again(turn, &more, current, listen);
                    continue;
                }
                if unchecked && self.report.stats.verify_failures <= FIX_ATTEMPTS {
                    unchecked = false;
                    if let Some(failure) = self.verify(cancel, listen)?
                        && self.report.stats.verify_failures <= FIX_ATTEMPTS
                    {
                        current.push(Message::assistant(turn.content, &[]).thought(turn.reasoning));
                        current.push(Message::user(failure));
                        continue;
                    }
                }
                let same = |old: &Exchange| old.answer.trim() == turn.content.trim();
                if !told_same && turn.content.len() > SAME_ANSWER && self.history.last().is_some_and(same) {
                    told_same = true;
                    self.answer_again(turn, SAME, current, listen);
                    continue;
                }
                let mut stop = if turn.cut_off() { Stop::CutOff } else { Stop::Finished };
                if !acted && self.claims_work(&turn.content, cancel) {
                    // It may be talking about an earlier request that did do something.
                    let before = self.history.iter().flat_map(|old| &old.steps).any(|step| acts(&step.tool));
                    if !told_claim {
                        told_claim = true;
                        must_act = !before && self.tools.access() != Access::Read;
                        if !before {
                            self.mark_false_answers(cancel);
                        }
                        listen(Event::TextReplaced(String::new()));
                        // The false answer stays out, because the model would copy it.
                        match current.last_mut() {
                            Some(last) if last.role == Role::User => last.content += &format!("\n\n{NOTHING_DONE}"),
                            _ => current.push(Message::user(NOTHING_DONE)),
                        }
                        continue;
                    }
                    if !before {
                        stop = Stop::NothingDone;
                    }
                }
                if stop == Stop::Finished
                    && !ran
                    && self.report.verification.is_none()
                    && self.claims_tests(&turn.content, cancel)
                {
                    if !told_untested {
                        told_untested = true;
                        self.answer_again(turn, NOT_TESTED, current, listen);
                        continue;
                    }
                    stop = Stop::NotTested;
                }
                return Ok(Answer { text: turn.content.trim().to_string(), stop });
            }

            let longest = self.config.max_rounds * LONGEST;
            if (idle >= self.config.max_rounds || self.report.stats.tool_rounds >= longest)
                && self.config.limited.load(Ordering::Relaxed)
            {
                return self.wrap_up(
                    Stop::RoundLimit,
                    unchecked,
                    &system,
                    current,
                    &schemas,
                    self.quieter(thinking),
                    cancel,
                    listen,
                );
            }

            self.report.stats.tool_rounds += 1;
            idle += 1;
            let cut = turn.cut_off();
            if cut && turn.reasoning.len() > turn.content.len() + calls_size(&turn.tool_calls) {
                thinking = thinking.less(); // it spent the reply thinking
            }
            current.push(Message::assistant(turn.content, &turn.tool_calls).thought(turn.reasoning));
            for call in &turn.tool_calls {
                if cancel.is_cancelled() {
                    return Err(Error::Cancelled);
                }
                let limit = (cut && call.arguments.is_err()).then_some(turn.usage.completion);
                if acts(&call.name)
                    && let Some(file) = call.text("path")
                {
                    contents.insert(self.content(&file));
                }
                let mut done = self.run_tool(call, limit, cancel, listen);
                unchecked |= done.changed.is_some();
                let new_edit = done.changed.as_ref().is_some_and(|file| contents.insert(self.content(file)));
                if new_edit {
                    idle = 0;
                }
                acted |= done.status == Status::Done && acts(&call.name);
                // It ran even when it failed, as a test that does not pass.
                ran |= call.name == "run_command" && done.status != Status::Denied && runs_code(call);
                refusals = if done.status == Status::Denied { refusals + 1 } else { 0 };
                edited |= done.changed.is_some();
                if circles.repeated(call, &done, new_edit) {
                    done.text += WARNING;
                } else if call.name == "run_command"
                    && runs_code(call)
                    && edited
                    && let Some(failure) = failure(&done.text)
                {
                    edited = false;
                    let times = failures.entry(failure).or_insert(0);
                    *times += 1;
                    if *times % SAME_FAILURE == 0 {
                        done.text += RETHINK;
                        rethink = true;
                    }
                    hopeless |= *times >= HOPELESS;
                }
                current.push(Message::tool(call, done.text));
            }
            if refusals >= REFUSALS {
                return self.wrap_up(
                    Stop::Refused,
                    unchecked,
                    &system,
                    current,
                    &schemas,
                    self.quieter(thinking),
                    cancel,
                    listen,
                );
            }
            if circles.stuck() || hopeless {
                return self.wrap_up(
                    Stop::Repeating,
                    unchecked,
                    &system,
                    current,
                    &schemas,
                    self.quieter(thinking),
                    cancel,
                    listen,
                );
            }
        }
    }

    /// Takes an answer off the screen and asks for another one.
    fn answer_again(&self, turn: Turn, why: &str, current: &mut Vec<Message>, listen: Listener) {
        listen(Event::TextReplaced(String::new()));
        current.push(Message::assistant(turn.content, &[]));
        current.push(Message::user(why));
    }

    /// After a few false answers in the conversation the model only writes more of them, even when told.
    fn mark_false_answers(&mut self, cancel: &Cancel) {
        for index in 0..self.history.len() {
            if self.claims_work(&self.history[index].answer, cancel) {
                self.history[index].mark_false();
            }
        }
    }

    /// Whether the answer tells the result of tests. Without a word about them nobody has to be asked, and the question
    /// goes around the sentences that have it, which often are the last ones.
    fn claims_tests(&self, answer: &str, cancel: &Cancel) -> bool {
        static WORDS: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?i)\b(test|teste|prueba|passou|passaram|passed|unittest|pytest)").unwrap());
        let Some(word) = WORDS.find_iter(answer).last() else { return false };
        let before = answer[..word.start()].chars().rev().take(CLAIM_LETTERS / 2).collect::<Vec<_>>();
        let part: String =
            before.into_iter().rev().chain(answer[word.start()..].chars().take(CLAIM_LETTERS / 2)).collect();
        let question =
            format!("Reply:\n{part}\n\nDoes the assistant say that tests were run, or what their result is?");
        let messages = [Message::system(TESTED_PROMPT.trim()), Message::user(question)];
        self.backend.yes_or_no(&messages, cancel).is_some_and(|yes| yes >= TESTED)
    }

    /// Whether the answer says that work was done. Small models say so without having called anything.
    fn claims_work(&self, answer: &str, cancel: &Cancel) -> bool {
        let start: String = answer.trim().chars().take(CLAIM_LETTERS).collect();
        let question = format!("Reply:\n{start}\n\nDoes the assistant say that it already did such work?");
        let messages = [Message::system(CLAIM_PROMPT.trim()), Message::user(question)];
        self.backend.yes_or_no(&messages, cancel).is_some_and(|yes| yes >= CLAIM)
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
        thinking: Thinking,
        cancel: &Cancel,
        listen: Listener,
    ) -> Result<Answer, Error> {
        let mut request = String::from("Stop here and do not call any more tools.");
        if unchecked {
            self.verify(cancel, listen)?;
            if let Some(tests) = &self.report.verification {
                let state = match (tests.builds, tests.ok) {
                    (false, true) => "The project's tests pass",
                    (false, false) => "The project's tests still fail",
                    (true, true) => "The project compiles",
                    (true, false) => "The project still does not compile",
                };
                request += &format!(" {state} ({}).", tests.summary);
            }
        }
        request += " In at most four sentences, in the user's language, say what you changed, what is still missing \
                    and what you would try next.";
        current.push(Message::user(request));
        // The tools stay in the request: without them the server would have to read the whole prompt again.
        let text = match self.next_turn(system, current, schemas, thinking, false, cancel, listen) {
            Ok(turn) => turn.content.trim().to_string(),
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            // The work is already done, so a failure here only costs the explanation.
            Err(_) => String::new(),
        };
        Ok(Answer { text, stop })
    }

    /// For the one reply that needs thinking, if the model can do it without reading everything again.
    fn harder(&self, thinking: Thinking) -> Thinking {
        let can = self.backend.abilities().is_some_and(|model| !model.effort_in_prompt());
        if can && thinking == Thinking::Off { Thinking::Low } else { thinking }
    }

    /// For a reply that does not need thinking. Some models read their effort in the first lines of the prompt, and
    /// changing it there would make the server read everything again.
    fn quieter(&self, thinking: Thinking) -> Thinking {
        let fixed = self.backend.abilities().is_some_and(|model| model.effort_in_prompt());
        if fixed { thinking } else { Thinking::Off }
    }

    /// Kern's tools, plus the ones that reach the extras.
    fn schemas(&self) -> Vec<Value> {
        let window = self.backend.context_window().unwrap_or(DEFAULT_WINDOW);
        let mut schemas = self.tools.schemas();
        schemas.extend(self.tools.extra_schemas(window * EXTRAS_PERCENT / 100 * LETTERS_PER_TOKEN));
        schemas
    }

    /// Fits the conversation into the window and gets one reply, trying again once if the connection breaks.
    #[allow(clippy::too_many_arguments)]
    fn next_turn(
        &mut self,
        system: &str,
        current: &mut Vec<Message>,
        schemas: &[Value],
        thinking: Thinking,
        must_act: bool,
        cancel: &Cancel,
        listen: Listener,
    ) -> Result<Turn, Error> {
        let backend = Arc::clone(&self.backend);
        let window = backend.context_window().unwrap_or(DEFAULT_WINDOW);
        // On a small window the project's code needs the room more than the answer does.
        let reserved = self.config.max_output.min(LEAST_OUTPUT).min(window / 4);
        let budget = window.saturating_sub(reserved + MARGIN);
        let count = |messages: &[Message]| {
            backend.count_prompt(messages, schemas).unwrap_or_else(|| estimate_tokens(messages, schemas) * 11 / 10)
        };
        let fitted =
            budget::fit(system, &self.history, current, &mut self.removed, budget, &count).ok_or(Error::TooLarge)?;
        if let Some(before) = fitted.before {
            self.shortened = true;
            listen(Event::Compacted { before, after: fitted.tokens });
        }
        let free = window.saturating_sub(fitted.tokens + MARGIN);
        let max_tokens = free.min(self.config.max_output).max(reserved) as u32;
        let request = Request { messages: &fitted.messages, tools: schemas, max_tokens, thinking, must_act };
        let mut retried = false;
        loop {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            listen(Event::Thinking { context_used: fitted.tokens, context_window: window });
            self.report.stats.llm_calls += 1;
            let mut streamed = false;
            let mut calls: BTreeMap<usize, Fields> = BTreeMap::new();
            let result = backend.chat(&request, cancel, &mut |piece| match piece {
                Piece::Read(share) => listen(Event::Read(share)),
                Piece::Text(text) => {
                    streamed = true;
                    listen(Event::Text(text.to_string()));
                }
                Piece::Thought(text) => listen(Event::Thought(text.to_string())),
                Piece::Call { index: call, name, arguments } => {
                    let mut draft = |field: &str, text: &str| {
                        let (name, field, text) = (name.to_string(), field.to_string(), text.to_string());
                        listen(Event::Drafting { call, name, field, text });
                    };
                    let fields = calls.entry(call).or_insert_with(|| {
                        draft("", "");
                        Fields::default()
                    });
                    fields.feed(arguments, &mut |field, text, _| draft(field, text));
                }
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

    /// `cut` is the size of a reply that ended before this call did.
    fn run_tool(&mut self, call: &ToolCall, cut: Option<u64>, cancel: &Cancel, listen: Listener) -> Done {
        let target = target(call);
        listen(Event::ToolStarted { name: call.name.clone(), target: target.clone() });
        let started = Instant::now();
        let result = match cut {
            Some(limit) => self.tools.run_cut(call, limit),
            None if copied_a_cut_text(call) => ToolResult::failed(COPIED.into()),
            None => self.tools.run(call, cancel),
        };
        let stats = &mut self.report.stats;
        stats.tool_calls += 1;
        match result.status {
            Status::Done => {}
            Status::Denied => stats.tool_denied += 1,
            Status::Failed => stats.tool_errors += 1,
        }
        if let Some(file) = &result.changed
            && !self.report.files_changed.contains(file)
        {
            self.report.files_changed.push(file.clone());
        }
        listen(Event::ToolFinished {
            name: call.name.clone(),
            target,
            status: result.status,
            summary: result.summary,
            seconds: started.elapsed().as_secs_f64(),
        });
        Done { text: result.text, status: result.status, changed: result.changed }
    }

    /// A number that stands for what the file has now.
    fn content(&self, file: &str) -> u64 {
        let mut hasher = DefaultHasher::new();
        let path = self.tools.workspace().root().join(file);
        (path.components().collect::<PathBuf>(), fs::read(&path).ok()).hash(&mut hasher);
        hasher.finish()
    }

    /// Runs the project's tests and returns what to tell the model when they fail.
    fn verify(&mut self, cancel: &Cancel, listen: Listener) -> Result<Option<String>, Error> {
        let checks = self.tools.checks(Some(&self.report.files_changed));
        if self.tools.access() == Access::Read || checks.is_empty() {
            return Ok(None);
        }
        listen(Event::VerifyStarted { builds: checks.iter().all(|check| check.builds) });
        let outcome = self.tools.verify(&checks, cancel);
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
            let what = if outcome.builds { "The project does not compile" } else { "The project's tests failed" };
            format!(
                "{what} after your edit. `{}`: {}.\n{}\n\nFind the cause in the code and fix it. \
                 If this failure has nothing to do with the request, leave it and say so.",
                outcome.command, outcome.summary, outcome.output
            )
        });
        self.report.verification = Some(outcome);
        Ok(failure)
    }
}

/// Letters that the model wrote in its calls.
fn calls_size(calls: &[ToolCall]) -> usize {
    calls.iter().map(|call| call.arguments.as_ref().map_or_else(String::len, |all| all.to_string().len())).sum()
}

fn acts(tool: &str) -> bool {
    !LOOKING.contains(&tool)
}

/// Whether the command may have tested something. The ones that only look at files did not.
fn runs_code(call: &ToolCall) -> bool {
    const ONLY_LOOK: [&str; 12] =
        ["ls", "cat", "head", "tail", "grep", "rg", "find", "pwd", "wc", "tree", "echo", "git"];
    let command = call.text("command").unwrap_or_default();
    let mut parts = command.split(['&', '|', ';']).filter_map(|part| part.split_whitespace().next());
    parts.any(|program| program != "cd" && !ONLY_LOOK.contains(&program))
}

/// The text of older calls is cut to save space, and a copy of that would replace a real file.
fn copied_a_cut_text(call: &ToolCall) -> bool {
    let arguments = call.arguments.as_ref().ok().and_then(Value::as_object);
    arguments.is_some_and(|all| all.values().filter_map(Value::as_str).any(|text| text.trim_end().ends_with(CUT_TEXT)))
}

/// Short description of what a call touches.
fn target(call: &ToolCall) -> String {
    let value = ["command", "pattern", "path", "action", "message", "name"].iter().find_map(|key| call.text(key));
    one_line(&value.unwrap_or_default(), 90)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_failure_is_known_in_another_run() {
        let python = |ms: u32, got: &str| {
            format!(
                "exit code 1\nF.\nFAIL: test_title (test_text.TestText.test_title)\nAssertionError: '{got}' != 'a'\nRan 2 tests in 0.0{ms}s\nFAILED (failures=1)"
            )
        };
        assert_eq!(failure(&python(1, "b")), failure(&python(2, "c")));
        assert_ne!(failure(&python(1, "b")), failure("exit code 1\nFAIL: test_other (x)\nFAILED (failures=1)"));
        let java = |line| format!("exit code 1\n[ERROR] /p/A.java:[{line},8] cannot find symbol\n[ERROR] For more");
        assert_eq!(failure(&java(12)), failure(&java(15)));
        assert_ne!(failure(&java(12)), failure("exit code 1\n[ERROR] /p/B.java:[1,8] ';' expected"));
        assert!(failure("exit code 2\nsomething else").is_some());
        for fine in ["exit code 0\nFAIL: x", "Error: not found", "stopped after 5s"] {
            assert_eq!(failure(fine), None);
        }
    }
}

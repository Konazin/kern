//! `kern demo`: the real interface and the real tools, on a made-up project, with ready answers in
//! place of the model.

mod texts;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use kern_llm::{Backend, Cancel, Error, Message, Piece, Request, Role, Thinking, ToolCall, Turn, estimate_tokens};
use kern_tools::{ExternalTool, Workspace};
use serde_json::{Value, json};

use self::texts::d;
use crate::config::{self, Config};
use crate::extras::Catalog;
use crate::language::Language;
use crate::sessions::{Session, Store, now};
use crate::tui::{self, Shared};

const FILES: &[(&str, &str)] = &[
    ("README.md", "# Shop\n\nA made-up project for trying Kern.\n"),
    ("tax.py", BROKEN),
    (
        "cart.py",
        "from tax import apply_tax\n\nPRICES = {\"shirt\": 50, \"mug\": 30}\n\n\ndef total(items):\n    return apply_tax(sum(PRICES[item] for item in items))\n\n\nif __name__ == \"__main__\":\n    print(\"Total:\", total([\"shirt\", \"mug\"]))\n",
    ),
    (
        "tests/test_tax.py",
        "import unittest\n\nfrom tax import apply_tax\n\n\nclass TaxTest(unittest.TestCase):\n    def test_adds_eight_percent(self):\n        self.assertEqual(apply_tax(100), 108.0)\n\n\nif __name__ == \"__main__\":\n    unittest.main()\n",
    ),
];
const BROKEN: &str = "RATE = 8  # percent\n\n\ndef apply_tax(amount):\n    return round(amount * RATE, 2)\n";
const WRONG: &str = "    return round(amount * RATE, 2)";
const RIGHT: &str = "    return round(amount * (1 + RATE / 100), 2)";

pub fn run(config: &Config) -> Result<ExitCode, String> {
    let (shared, project) = shared(config)?;
    tui::run(shared, &project, config.mouse)
}

/// The made-up projects, and what the tabs need to work on them.
pub fn shared(config: &Config) -> Result<(Shared, PathBuf), String> {
    let data = config::data_folder()?.join("demo");
    // Each language has its own projects, with their own conversations.
    let folder = data.join(Language::current().code());
    let project = folder.join(d().project);
    prepare(&data, &folder, &project).map_err(|error| format!("{}: {error}", data.display()))?;
    let shown = folder.display().to_string();
    let shared = Shared {
        model: Arc::new(Script),
        sandbox: tui::sandbox(config, &data),
        extras: Arc::new(Catalog::new(&Config::default(), &data, vec![Arc::new(Weather)])),
        settings: config.agent(&data),
        internet: config.internet(&data),
        timeouts: config.timeouts(),
        task_list: config.task_list,
        cut: config.cut(),
        about: Arc::new(move || (d().name.into(), (d().details)(&shown))),
        prepare: Arc::new(|_| Ok(())),
        models: None,
        data,
    };
    Ok((shared, project))
}

/// The projects start over every time; only the conversations stay.
fn prepare(data: &Path, folder: &Path, project: &Path) -> std::io::Result<()> {
    for old in [folder, &data.join("undo")] {
        if old.exists() {
            fs::remove_dir_all(old)?;
        }
    }
    let states = [CLEAN, VOID, NEBULA, FLARES, GIANT, PULSAR, ECLIPSE, SUPERNOVA];
    let folders = std::iter::once(project.to_path_buf()).chain(d().stars.map(|name| folder.join(name)));
    thread::scope(|scope| {
        let tasks: Vec<_> =
            folders.zip(states).map(|(path, steps)| scope.spawn(move || create(&path, steps))).collect();
        tasks.into_iter().try_for_each(|task| task.join().unwrap())
    })?;

    let store = Store::open(data, &Workspace::new(project)?);
    if store.list().is_empty() {
        let minutes = [25, 60 * 5, 60 * 30];
        for ((question, answer), minutes) in d().examples.into_iter().zip(minutes) {
            let time = now() - minutes * 60_000;
            let turns = vec![kern_core::Exchange::new(question, answer)];
            store.save(&Session { id: time, updated: time, turns, ..Session::new(question) })?;
        }
    }
    Ok(())
}

/// What is done to a project to leave it in one state: a git command, or a line added to a file.
#[derive(Clone, Copy)]
enum Step {
    Git(&'static [&'static str]),
    Add(&'static str, &'static str),
}
use Step::{Add, Git};

const COMMIT: Step = Git(&["commit", "-am", "Update"]);
const CLEAN: &[Step] = &[Git(&["add", "."]), Git(&["commit", "-m", "First version"])];
const VOID: &[Step] = &[];
const NEBULA: &[Step] = &[Git(&["status"])];
const FLARES: &[Step] = &[CLEAN[0], CLEAN[1], Add("README.md", "Changed."), Add("notes.md", "New.")];
const GIANT: &[Step] = &[CLEAN[0], CLEAN[1], Add("README.md", "Changed."), Git(&["add", "."])];
// Another branch stands for the remote.
const PULSAR: &[Step] = &[
    CLEAN[0],
    CLEAN[1],
    Git(&["branch", "remote"]),
    Git(&["branch", "-u", "remote"]),
    Add("README.md", "One."),
    COMMIT,
];
const ECLIPSE: &[Step] = &[
    CLEAN[0],
    CLEAN[1],
    Git(&["switch", "-c", "remote"]),
    Add("README.md", "One."),
    COMMIT,
    Git(&["switch", "main"]),
    Git(&["branch", "-u", "remote"]),
];
const SUPERNOVA: &[Step] = &[
    CLEAN[0],
    CLEAN[1],
    Git(&["switch", "-c", "other"]),
    Add("README.md", "One side."),
    COMMIT,
    Git(&["switch", "main"]),
    Add("README.md", "The other side."),
    COMMIT,
    Git(&["merge", "other"]),
];

fn create(project: &Path, steps: &[Step]) -> std::io::Result<()> {
    fs::create_dir_all(project.join("tests"))?;
    for (name, content) in FILES {
        fs::write(project.join(name), content)?;
    }
    let git = |args: &[&str]| {
        // Without git the demo still works, only without the stars and the commit.
        let _ =
            Command::new("git").current_dir(project).args(args).stdout(Stdio::null()).stderr(Stdio::null()).status();
    };
    if !steps.is_empty() {
        git(&["init", "-b", "main"]);
        for setting in [["user.name", "Kern"], ["user.email", "demo@localhost"], ["commit.gpgsign", "false"]] {
            git(&["config", setting[0], setting[1]]);
        }
    }
    for step in steps {
        match step {
            Git(args) => git(args),
            Add(name, line) => {
                let path = project.join(name);
                let content = fs::read_to_string(&path).unwrap_or_default();
                fs::write(path, format!("{content}{line}\n"))?;
            }
        }
    }
    Ok(())
}

const COUPON: &str = "\
COUPONS = {\"WELCOME\": 10, \"HOLIDAY\": 25}  # percent


def apply_coupon(amount, code):
    \"\"\"Unknown coupons change nothing.\"\"\"
    discount = COUPONS.get(code.strip().upper(), 0)
    return round(amount * (1 - discount / 100), 2)


def best_coupon():
    \"\"\"The code with the largest discount.\"\"\"
    return max(COUPONS, key=COUPONS.get)


def describe(code):
    discount = COUPONS.get(code.strip().upper())
    if discount is None:
        return \"unknown coupon\"
    return f\"{discount}% off\"
";

// Known words, in every language at once.
const FIX: &[&str] = &["corrig", "conserta", "arruma", "fix", "imposto", "impuesto", "tax"];
const CREATE: &[&str] = &["cria", "crea"];
const INSTALL: &[&str] = &["instal"];
const WEATHER: &[&str] = &["clima", "weather"];
const COMMAND: &[&str] = &["comando", "command"];
const HELP: &[&str] = &["ajuda", "ayuda", "help"];
const LONG: &[&str] = &["longa", "larga", "long"];
const SLOW: &[&str] = &["demora", "tarda", "slow"];
const ERROR: &[&str] = &["erro"];

/// Stands for a tool that a plugin would bring.
struct Weather;

impl ExternalTool for Weather {
    fn source(&self) -> &str {
        d().weather_source
    }

    fn name(&self) -> &str {
        "weather"
    }

    fn description(&self) -> &str {
        "Weather forecast for a city"
    }

    fn parameters(&self) -> Value {
        json!({"type": "object", "properties": {"city": {"type": "string"}}, "required": ["city"]})
    }

    fn reads_only(&self) -> bool {
        true
    }

    fn call(&self, arguments: &Value, _: &Cancel) -> Result<String, String> {
        let city = arguments["city"].as_str().ok_or("the argument 'city' is missing")?;
        Ok((d().forecast)(city))
    }
}

/// Answers by looking for a known word in the request.
struct Script;

enum Reply {
    Say(String),
    Use(&'static str, Vec<(&'static str, Value)>),
}

impl Script {
    /// `results` holds what the tools answered so far for this request.
    fn reply(request: &str, results: &[&str]) -> Reply {
        let text = request.to_lowercase();
        let has = |words: &[&str]| words.iter().any(|word| text.contains(word));
        let say = |text: &str| Reply::Say(text.into());
        let python = if cfg!(windows) { "python" } else { "python3" };
        let last = results.last().copied().unwrap_or_default();
        // The tools write this when the person says no.
        let refused = last.contains("did not approve");
        let reason = last.split("and said: ").nth(1).and_then(|rest| rest.lines().next());

        let texts = d();
        if request.starts_with("The project's tests failed") {
            return say(texts.still_failing);
        }
        if last.contains("session is read-only") {
            return say(texts.planning);
        }
        if let Some(reason) = reason {
            return Reply::Say((texts.understood)(reason));
        }
        if refused {
            return say(texts.refused);
        }
        if has(FIX) {
            return match results.len() {
                0 => Reply::Use(
                    texts.will_look,
                    vec![("read_file", json!({"path": "tax.py"})), ("read_file", json!({"path": "tests/test_tax.py"}))],
                ),
                2 if results[0].contains(WRONG.trim()) => Reply::Use(
                    texts.cause,
                    vec![("edit_file", json!({"path": "tax.py", "old_text": WRONG, "new_text": RIGHT}))],
                ),
                2 => say(texts.already_fixed),
                _ => say(texts.fixed),
            };
        }
        if has(CREATE) {
            return match results.len() {
                0 => {
                    Reply::Use(texts.will_create, vec![("write_file", json!({"path": "coupon.py", "content": COUPON}))])
                }
                _ => say(texts.created),
            };
        }
        if has(&["commit"]) {
            return match results.len() {
                0 => Reply::Use("", vec![("git", json!({"action": "status"}))]),
                1 => {
                    let mut paths = vec!["tax.py", "coupon.py"];
                    paths.retain(|name| last.contains(name));
                    if paths.is_empty() {
                        return say(texts.nothing_to_commit);
                    }
                    Reply::Use("", vec![("git_commit", json!({"message": texts.commit_message, "paths": paths}))])
                }
                _ => say(texts.committed),
            };
        }
        if has(INSTALL) {
            return match results.len() {
                0 => Reply::Use(
                    texts.risky,
                    vec![("run_command", json!({"command": format!("{python} -m pip --version")}))],
                ),
                _ => say(texts.risky_done),
            };
        }
        if has(WEATHER) {
            return match results.len() {
                0 => Reply::Use("", vec![("load_extra", json!({"name": "weather"}))]),
                1 => {
                    let arguments = json!({"name": "weather", "arguments": {"city": "Fortaleza"}});
                    Reply::Use("", vec![("use_extra", arguments)])
                }
                _ => Reply::Say((texts.weather_said)(last)),
            };
        }
        if has(COMMAND) {
            return match results.len() {
                0 => Reply::Use("", vec![("run_command", json!({"command": format!("{python} cart.py")}))]),
                _ => Reply::Say(format!("{}\n```\n{last}\n```", texts.program_said)),
            };
        }
        match () {
            () if has(HELP) => say(texts.help),
            () if has(LONG) => say(texts.long),
            () if has(SLOW) => say(texts.slow),
            () => say(texts.hello),
        }
    }
}

/// Waits in small steps, so that stopping is immediate.
fn pause(time: Duration, cancel: &Cancel) -> Result<(), Error> {
    const STEP: Duration = Duration::from_millis(20);
    for _ in 0..time.as_millis().div_ceil(STEP.as_millis()) {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        thread::sleep(STEP);
    }
    Ok(())
}

impl Backend for Script {
    fn chat(&self, request: &Request, cancel: &Cancel, on_piece: &mut dyn FnMut(Piece)) -> Result<Turn, Error> {
        let messages = request.messages;
        let start = messages.iter().rposition(|message| message.role == Role::User).unwrap_or(0);
        let results: Vec<&str> =
            messages[start..].iter().filter(|m| m.role == Role::Tool).map(|m| m.content.as_str()).collect();
        let text = messages[start].content.to_lowercase();
        let has = |words: &[&str]| words.iter().any(|word| text.contains(word));
        let slow = has(SLOW) && results.is_empty();
        pause(Duration::from_millis(if slow { 15_000 } else { 900 }), cancel)?;
        if has(ERROR) && !has(FIX) {
            return Err(Error::Unreachable(d().name.into()));
        }

        if request.thinking != Thinking::Off {
            for word in d().thought.split_inclusive(' ').cycle().take(30 * request.thinking as usize) {
                pause(Duration::from_millis(40), cancel)?;
                on_piece(Piece::Thought(word));
            }
        }
        let (content, calls) = match Self::reply(&messages[start].content, &results) {
            Reply::Say(text) => (text, Vec::new()),
            Reply::Use(text, calls) => (text.to_string(), calls),
        };
        for word in content.split_inclusive([' ', '\n']) {
            pause(Duration::from_millis(20), cancel)?;
            on_piece(Piece::Text(word));
        }
        // In pieces, as a real model writes them.
        for (index, (name, arguments)) in calls.iter().enumerate() {
            // The file comes first, as models do.
            let mut fields: Vec<String> = arguments
                .as_object()
                .into_iter()
                .flatten()
                .map(|(name, value)| format!("\"{name}\": {value}"))
                .collect();
            fields.sort_by_key(|field| !field.starts_with("\"path"));
            let letters: Vec<char> = format!("{{{}}}", fields.join(", ")).chars().collect();
            for part in letters.chunks(4) {
                pause(Duration::from_millis(20), cancel)?;
                on_piece(Piece::Call { index, name, arguments: &part.iter().collect::<String>() });
            }
        }
        let call = |(i, (name, arguments)): (usize, (&str, Value))| ToolCall {
            id: format!("demo-{start}-{}", results.len() + i),
            name: name.into(),
            arguments: Ok(arguments),
        };
        Ok(Turn {
            content,
            tool_calls: calls.into_iter().enumerate().map(call).collect(),
            finish_reason: "stop".into(),
            ..Turn::default()
        })
    }

    fn yes_or_no(&self, _messages: &[Message], cancel: &Cancel) -> Option<f64> {
        pause(Duration::from_millis(900), cancel).ok()?;
        Some(0.942)
    }

    /// Counts more than there is, so the hole visibly grows in a short conversation.
    fn count_prompt(&self, messages: &[Message], tools: &[Value]) -> Option<usize> {
        Some(estimate_tokens(messages, tools) + 200 * messages.len().saturating_sub(2))
    }

    fn context_window(&self) -> Option<usize> {
        Some(8192)
    }

    fn model_name(&self) -> Option<String> {
        None
    }
}

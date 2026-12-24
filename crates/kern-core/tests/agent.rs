//! The whole loop with real tools on real files; only the model is scripted.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use kern_core::{Agent, Answer, Config, Error, Event, Stop};
use kern_llm::{Backend, Cancel, Message, Request, Role, ToolCall, Turn};
use kern_tools::{Access, Approval, ExternalTool, Toolbox};
use serde_json::{Value, json};

type Reply = Result<Turn, kern_llm::Error>;

struct Script {
    replies: Mutex<Vec<Reply>>,
    seen: Mutex<Vec<Vec<Message>>>,
    /// Names in the latest request.
    tools: Mutex<Vec<String>>,
    window: usize,
}

impl Backend for Script {
    fn chat(&self, request: &Request, _: &Cancel, on_text: &mut dyn FnMut(&str)) -> Reply {
        self.seen.lock().unwrap().push(request.messages.to_vec());
        let name = |tool: &Value| tool["function"]["name"].as_str().unwrap().to_string();
        *self.tools.lock().unwrap() = request.tools.iter().map(name).collect();
        let turn = self.replies.lock().unwrap().remove(0)?;
        if !turn.content.is_empty() {
            on_text(&turn.content);
        }
        Ok(turn)
    }

    fn count_prompt(&self, _: &[Message], _: &[Value]) -> Option<usize> {
        None
    }

    fn context_window(&self) -> Option<usize> {
        Some(self.window)
    }

    fn model_name(&self) -> Option<String> {
        None
    }
}

fn say(text: &str) -> Reply {
    Ok(Turn { content: text.into(), finish_reason: "stop".into(), ..Turn::default() })
}

fn call(name: &str, arguments: Value) -> Reply {
    let calls = vec![ToolCall::parse("c", name, &arguments.to_string())];
    Ok(Turn { tool_calls: calls, finish_reason: "tool_calls".into(), ..Turn::default() })
}

fn edit(old: &str, new: &str) -> Reply {
    call("edit_file", json!({"path": "calc.py", "old_text": old, "new_text": new}))
}

struct Run {
    _base: tempfile::TempDir,
    root: PathBuf,
    agent: Agent,
    script: Arc<Script>,
    events: Vec<Event>,
}

impl Run {
    fn new(replies: Vec<Reply>, window: usize) -> Self {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("app");
        fs::create_dir_all(root.join("tests")).unwrap();
        fs::write(root.join("calc.py"), "def double(n):\n    return n * 3\n").unwrap();
        let test = "import unittest\nfrom calc import double\n\n\nclass T(unittest.TestCase):\n    def test_it(self):\n        self.assertEqual(double(2), 4)\n";
        fs::write(root.join("tests/test_calc.py"), test).unwrap();
        let script =
            Arc::new(Script { replies: Mutex::new(replies), seen: Mutex::default(), tools: Mutex::default(), window });
        let tools =
            Toolbox::new(&root, Path::new(&base.path().join("data")), Access::Full, Arc::new(|_: &Approval| true))
                .unwrap();
        let agent = Agent::new(script.clone(), tools, Config::default());
        Self { _base: base, root, agent, script, events: Vec::new() }
    }

    fn ask(&mut self, text: &str) -> Result<Answer, Error> {
        let events = &mut self.events;
        self.agent.ask(text, &Cancel::default(), &mut |event| events.push(event))
    }

    fn calls_left(&self) -> usize {
        self.script.replies.lock().unwrap().len()
    }
}

#[test]
fn a_wrong_fix_is_caught_by_the_tests_and_corrected() {
    let mut run =
        Run::new(vec![edit("n * 3", "n * 4"), say("Pronto."), edit("n * 4", "n * 2"), say("Corrigido.")], 8192);
    let answer = run.ask("conserta").unwrap();
    assert_eq!(answer, Answer { text: "Corrigido.".into(), stop: Stop::Finished });
    assert!(fs::read_to_string(run.root.join("calc.py")).unwrap().contains("n * 2"));
    let seen = run.script.seen.lock().unwrap();
    assert!(seen[2].last().unwrap().content.contains("8 != 4"), "the model must see the real failure");
    drop(seen);
    let report = run.agent.report();
    assert_eq!((report.stats.verify_runs, report.stats.verify_failures), (2, 1));
    assert!(report.verification.as_ref().unwrap().ok);
    assert_eq!(report.files_changed, ["calc.py"]);
}

#[test]
fn a_model_that_cannot_fix_it_stops_and_reports_the_failure() {
    let mut replies = Vec::new();
    for n in 4..7 {
        replies.push(edit(&format!("n * {}", n - 1), &format!("n * {n}")));
        replies.push(say("Pronto."));
    }
    let mut run = Run::new(replies, 8192);
    run.ask("conserta").unwrap();
    assert_eq!(run.calls_left(), 0);
    assert!(!run.agent.report().verification.as_ref().unwrap().ok);
}

#[test]
fn a_model_going_in_circles_is_told_and_then_stopped() {
    let list = || call("list_files", json!({}));
    let read = || call("read_file", json!({"path": "calc.py"}));
    let (mut same, mut alternating) = (vec![], vec![]);
    for _ in 0..5 {
        same.push(list());
        alternating.extend([list(), read()]);
    }
    for (mut replies, rounds) in [(same, 5), (alternating, 7)] {
        replies.truncate(rounds);
        replies.push(say("Faltou corrigir."));
        let mut run = Run::new(replies, 8192);
        let answer = run.ask("x").unwrap();
        assert_eq!(answer, Answer { text: "Faltou corrigir.".into(), stop: Stop::Repeating });
        assert_eq!((run.agent.report().stats.tool_rounds, run.calls_left()), (rounds, 0));
        let seen = run.script.seen.lock().unwrap();
        let warned = |n: usize| seen[n].last().unwrap().content.contains("already made this exact call");
        assert!(!warned(2) && warned(rounds - 1));
    }
}

#[test]
fn the_warning_gives_the_model_a_way_out() {
    let list = || call("list_files", json!({}));
    let mut run = Run::new(vec![list(), list(), list(), edit("n * 3", "n * 2"), say("Corrigido.")], 8192);
    assert_eq!(run.ask("x").unwrap(), Answer { text: "Corrigido.".into(), stop: Stop::Finished });
    assert!(run.agent.report().verification.as_ref().unwrap().ok);
}

#[test]
fn reading_again_after_each_edit_is_not_a_circle() {
    let mut replies = Vec::new();
    for n in 4..10 {
        replies.push(call("read_file", json!({"path": "tests/test_calc.py"})));
        replies.push(edit(&format!("n * {}", n - 1), &format!("n * {n}")));
    }
    replies.extend([edit("n * 9", "n * 2"), say("Pronto.")]);
    assert_eq!(Run::new(replies, 8192).ask("x").unwrap().stop, Stop::Finished);
}

#[test]
fn work_cut_short_still_checks_the_edits_and_answers() {
    let mut replies = vec![edit("n * 3", "n * 4")];
    replies.extend((0..5).map(|_| call("list_files", json!({}))));
    replies.push(say("Os testes ainda falham."));
    let mut run = Run::new(replies, 8192);
    let answer = run.ask("x").unwrap();
    assert_eq!(answer, Answer { text: "Os testes ainda falham.".into(), stop: Stop::Repeating });
    assert!(!run.agent.report().verification.as_ref().unwrap().ok);
    let seen = run.script.seen.lock().unwrap();
    assert!(seen.last().unwrap().last().unwrap().content.contains("tests still fail"));
}

#[test]
fn a_broken_reply_is_tried_once_more_and_empty_ones_give_up() {
    let broken = || Err(kern_llm::Error::Broken("x".into()));
    let mut run = Run::new(vec![broken(), say("oi"), broken(), broken(), say(""), say(""), say("")], 8192);
    assert_eq!(run.ask("a").unwrap().text, "oi");
    assert!(matches!(run.ask("b"), Err(Error::Model(_))));
    assert!(matches!(run.ask("c"), Err(Error::Empty { .. })));
}

#[test]
fn a_call_written_as_text_runs_and_leaves_the_screen_clean() {
    let text = "Vou olhar. <tool_call>{\"name\": \"read_file\", \"arguments\": {\"path\": \"calc.py\"}}</tool_call>";
    let mut run = Run::new(vec![say(text), say("Triplica.")], 8192);
    assert_eq!(run.ask("o que faz?").unwrap().text, "Triplica.");
    assert!(run.events.contains(&Event::TextReplaced("Vou olhar.".into())));
    let seen = run.script.seen.lock().unwrap();
    assert!(seen[1].last().unwrap().content.contains("2:     return n * 3"));
}

#[test]
fn a_long_session_never_passes_the_window() {
    let mut replies = Vec::new();
    for n in 0..12 {
        replies.push(call("write_file", json!({"path": format!("f{n}.txt"), "content": "palavra ".repeat(1500)})));
        replies.push(call("read_file", json!({"path": format!("f{n}.txt")})));
    }
    // The project's test was already failing, so the model is asked about it again before it can finish.
    replies.extend((0..3).map(|_| say("fim")));
    let mut run = Run::new(replies, 4096);
    run.ask("escreve doze arquivos").unwrap();
    let seen = run.script.seen.lock().unwrap();
    for messages in seen.iter() {
        assert!(messages.iter().any(|m| m.role == Role::User && m.content == "escreve doze arquivos"));
    }
    assert!(
        run.events.iter().all(|e| !matches!(e, Event::Thinking { context_used, .. } if *context_used > 4096 - 1024))
    );
    assert!(run.events.iter().any(|e| matches!(e, Event::Compacted { .. })));
}

#[test]
fn only_finished_requests_enter_the_conversation() {
    let mut run = Run::new(vec![say("primeira"), Err(kern_llm::Error::Cancelled), say("terceira")], 8192);
    run.ask("um").unwrap();
    assert!(matches!(run.ask("dois"), Err(Error::Cancelled)));
    run.ask("três").unwrap();
    let seen = run.script.seen.lock().unwrap();
    let texts: Vec<&str> = seen[2][1..].iter().map(|m| m.content.as_str()).collect();
    assert_eq!(texts, ["um", "primeira", "três"]);
}

struct Outside {
    name: &'static str,
    description: String,
}

impl ExternalTool for Outside {
    fn source(&self) -> &str {
        "teste"
    }

    fn name(&self) -> &str {
        self.name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn parameters(&self) -> Value {
        json!({"type": "object", "properties": {}})
    }

    fn call(&self, _: &Value, _: &Cancel) -> Result<String, String> {
        Ok(String::new())
    }
}

#[test]
fn outside_tools_never_take_more_than_their_share() {
    let mut run = Run::new(vec![say("um"), say("dois")], 4096);
    // The share is 614 tokens, so only one of the long ones fits.
    for (name, words) in [("short", 10), ("long", 200), ("longer", 300), ("last", 10)] {
        let tool = Outside { name, description: "palavra ".repeat(words) };
        run.agent.tools().add_external(Arc::new(tool)).unwrap();
    }
    run.ask("oi").unwrap();
    run.ask("oi").unwrap();
    let sent = run.script.tools.lock().unwrap().clone();
    assert!(sent.contains(&"read_file".to_string()));
    assert_eq!(sent[sent.len() - 3..], ["short", "long", "last"]);
    let told: Vec<_> = run.events.iter().filter(|event| matches!(event, Event::ToolsLeftOut(_))).collect();
    assert_eq!(told, [&Event::ToolsLeftOut(vec!["longer".into()])], "once, not on every request");
}

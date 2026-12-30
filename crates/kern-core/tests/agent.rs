//! The whole loop with real tools on real files; only the model is scripted.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use kern_core::{Agent, Answer, Config, Error, Event, Exchange, Stop};
use kern_llm::{Backend, Cancel, Dial, Message, Piece, Request, Role, Thinking, ToolCall, Turn};
use kern_tools::{Access, Approval, ExternalTool, Summary, Toolbox};
use serde_json::{Value, json};

type Reply = Result<Turn, kern_llm::Error>;

struct Script {
    replies: Mutex<Vec<Reply>>,
    seen: Mutex<Vec<Vec<Message>>>,
    /// Names in the latest request.
    tools: Mutex<Vec<String>>,
    /// Whether each request demanded a tool call.
    must_act: Mutex<Vec<bool>>,
    /// Largest reply that each request allowed, and how much thinking it asked for.
    asked: Mutex<Vec<(u32, Thinking)>>,
    window: usize,
}

impl Backend for Script {
    fn chat(&self, request: &Request, _: &Cancel, on_piece: &mut dyn FnMut(Piece)) -> Reply {
        self.seen.lock().unwrap().push(request.messages.to_vec());
        self.must_act.lock().unwrap().push(request.must_act);
        self.asked.lock().unwrap().push((request.max_tokens, request.thinking));
        let name = |tool: &Value| tool["function"]["name"].as_str().unwrap().to_string();
        *self.tools.lock().unwrap() = request.tools.iter().map(name).collect();
        let turn = self.replies.lock().unwrap().remove(0)?;
        for (index, call) in turn.tool_calls.iter().enumerate() {
            let arguments = call.arguments.as_ref().map_or_else(String::clone, Value::to_string);
            on_piece(Piece::Call { index, name: &call.name, arguments: &arguments });
        }
        if !turn.content.is_empty() {
            on_piece(Piece::Text(&turn.content));
        }
        Ok(turn)
    }

    /// Stands for the question of whether an answer says that work was done.
    fn yes_or_no(&self, messages: &[Message], _: &Cancel) -> Option<f64> {
        let about_tests = messages[0].content.contains("tests were run");
        let claim = if about_tests { "testes passam" } else { "Criei" };
        Some(if messages.last()?.content.contains(claim) { 1.0 } else { 0.0 })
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
    thinking: Dial,
    about: Arc<Mutex<String>>,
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
        let script = Arc::new(Script {
            replies: Mutex::new(replies),
            seen: Mutex::default(),
            tools: Mutex::default(),
            must_act: Mutex::default(),
            asked: Mutex::default(),
            window,
        });
        let tools =
            Toolbox::new(&root, Path::new(&base.path().join("data")), Access::Full, Arc::new(|_: &Approval| true))
                .unwrap();
        let config = Config::default();
        let (thinking, about) = (config.thinking.clone(), config.about.clone());
        let agent = Agent::new(script.clone(), tools, config);
        Self { _base: base, root, agent, script, thinking, about, events: Vec::new() }
    }

    fn ask(&mut self, text: &str) -> Result<Answer, Error> {
        let events = &mut self.events;
        self.agent.ask(text, &Cancel::default(), &mut |event| events.push(event))
    }

    /// Leaves the project with passing tests, for requests that are not about them.
    fn fix(&self) {
        fs::write(self.root.join("calc.py"), "def double(n):\n    return n * 2\n").unwrap();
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
fn a_call_cut_by_the_limit_is_explained_and_costs_less_thinking() {
    let raw = r#"{"path": "src/App.java", "content": "package com;\n\nclass"#;
    let cut = Ok(Turn {
        tool_calls: vec![ToolCall::parse("c", "write_file", raw)],
        reasoning: "Vamos ver. ".repeat(40),
        finish_reason: "length".into(),
        ..Turn::default()
    });
    let mut run = Run::new(vec![cut, say("Vou em partes."), say("Está completo.")], 16384);
    run.fix();
    run.thinking.set(Thinking::Medium);
    run.ask("cria").unwrap();
    assert!(run.events.iter().any(|event| matches!(
        event,
        Event::ToolFinished { target, summary: Summary::FirstPart(2), .. } if target == "src/App.java"
    )));
    let draft = |event: &Event| matches!(event, Event::Drafting { field, text, .. } if field == "content" && text == "package com;\n\nclass");
    assert!(run.events.iter().any(draft), "the file is seen while it is written");
    let seen = run.script.seen.lock().unwrap();
    assert!(seen[1].last().unwrap().content.contains("only its first 2 lines"));
    assert!(seen[1][seen[1].len() - 2].reasoning_content.starts_with("Vamos ver."), "the thinking goes back");
    let asked = run.script.asked.lock().unwrap();
    assert_eq!((asked[0].1, asked[1].1), (Thinking::Medium, Thinking::Low));
    assert!(asked[0].0 > 8000, "a reply may use the free room: {}", asked[0].0);
}

#[test]
fn a_file_cut_by_the_limit_is_kept_and_continued() {
    let write = |content: &str, whole: bool| {
        let raw = json!({"path": "new.py", "content": content}).to_string();
        let raw = if whole { raw } else { raw[..raw.len() - 2].to_string() };
        let finish_reason = if whole { "tool_calls" } else { "length" }.into();
        Ok(Turn { tool_calls: vec![ToolCall::parse("c", "write_file", &raw)], finish_reason, ..Turn::default() })
    };
    let replies = vec![write("a = 1\nb = 2\nc =", false), say("Pronto."), write("b = 2\nc = 3\n", true), say("Feito.")];
    let mut run = Run::new(replies, 8192);
    run.fix();
    assert_eq!(run.ask("cria").unwrap().text, "Feito.");
    assert_eq!(fs::read_to_string(run.root.join("new.py")).unwrap(), "a = 1\nb = 2\nc = 3\n");
    let seen = run.script.seen.lock().unwrap();
    assert!(seen[2].last().unwrap().content.contains("still misses its end"));
    drop(seen);
    // A file that was already there is never replaced by a part of another.
    let raw = r#"{"path": "calc.py", "content": "x = 1\ny"#;
    let cut = Turn {
        tool_calls: vec![ToolCall::parse("c", "write_file", raw)],
        finish_reason: "length".into(),
        ..Turn::default()
    };
    run.script.replies.lock().unwrap().extend([Ok(cut), say("Não deu.")]);
    run.ask("muda").unwrap();
    assert!(fs::read_to_string(run.root.join("calc.py")).unwrap().contains("def double"));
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
fn work_goes_on_while_it_changes_files() {
    let look = |n: usize| call("search_files", json!({"pattern": format!("word{n}")}));
    let mut replies: Vec<Reply> =
        (0..100)
            .map(|n| {
                if n % 20 == 0 { edit(&format!("n * {}", n / 20 + 3), &format!("n * {}", n / 20 + 4)) } else { look(n) }
            })
            .collect();
    replies.extend([edit("n * 8", "n * 2"), say("Pronto.")]);
    let mut run = Run::new(replies, 8192);
    assert_eq!(run.ask("x").unwrap().stop, Stop::Finished);
    assert_eq!(run.agent.report().stats.tool_rounds, 101);

    // Undoing and doing the same again is not work.
    let undo = |n: usize| if n % 2 == 0 { edit("n * 3", "n * 2") } else { edit("n * 2", "n * 3") };
    let round = |n: usize| if n % 10 < 2 { undo(n) } else { look(n) };
    let mut replies: Vec<Reply> = (0..42).map(round).collect();
    replies.extend([look(42), say("Parei.")]);
    assert_eq!(Run::new(replies, 8192).ask("x").unwrap().stop, Stop::RoundLimit);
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
fn the_task_list_is_optional_and_what_is_left_is_remembered() {
    let list = |tasks: &[&str]| call("update_tasks", json!({"tasks": tasks}));
    let mut run = Run::new(vec![say("ok")], 8192);
    run.ask("oi").unwrap();
    assert!(!run.script.tools.lock().unwrap().contains(&"update_tasks".into()));

    let mut run = Run::new(
        vec![
            list(&["fix double", "write notes"]),
            edit("n * 3", "n * 2"),
            list(&["[x] fix double", "[ ] write notes"]),
            say("pronto"),
            call("write_file", json!({"path": "notes.txt", "content": "ok"})),
            list(&["[x] fix double", "[x] write notes"]),
            say("tudo pronto"),
        ],
        8192,
    );
    run.agent.tools().set_task_list(true);
    assert_eq!(run.ask("conserta e anota").unwrap().text, "tudo pronto");
    assert!(run.script.tools.lock().unwrap().contains(&"update_tasks".into()));
    let seen = run.script.seen.lock().unwrap();
    assert!(seen[4].last().unwrap().content.starts_with("[Your task list still has: write notes."));
    assert_eq!(seen[3].last().unwrap().content, "1 of 2 done. Next: write notes");
}

#[test]
fn the_task_list_outlives_a_full_window() {
    let mut replies = vec![call("update_tasks", json!({"tasks": ["[x] first", "second"]}))];
    for n in 0..12 {
        replies.push(call("write_file", json!({"path": format!("f{n}.txt"), "content": "palavra ".repeat(1500)})));
    }
    replies.extend((0..5).map(|_| say("fim")));
    let mut run = Run::new(replies, 4096);
    run.agent.tools().set_task_list(true);
    run.ask("faz as duas").unwrap();
    let seen = run.script.seen.lock().unwrap();
    let request = |messages: &[Message]| messages.iter().find(|m| m.role == Role::User).unwrap().content.clone();
    assert!(request(&seen[12]).contains("[Your task list:\n[x] first\n[ ] second]"));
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
        assert!(messages.iter().any(|m| m.role == Role::User && m.content.starts_with("escreve doze arquivos")));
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

#[test]
fn the_next_request_sees_what_was_really_done() {
    let mut run = Run::new(vec![edit("n * 3", "n * 2"), say("Corrigido."), say("De nada.")], 8192);
    run.ask("conserta").unwrap();
    run.ask("valeu").unwrap();
    let seen = run.script.seen.lock().unwrap();
    let last = &seen[2];
    assert_eq!(last.len(), 6);
    assert_eq!(last[2].tool_calls[0].function.name, "edit_file");
    assert_eq!(last[3].tool_call_id.as_ref(), Some(&last[2].tool_calls[0].id));
    assert_eq!(last[4].content, "Corrigido.");
}

#[test]
fn an_answer_that_only_says_it_did_the_work_is_not_accepted() {
    let create = || call("write_file", json!({"path": "novo.py", "content": "x = 1\n"}));
    let mut run = Run::new(vec![say("Criei novo.py."), create(), say("Criei novo.py.")], 8192);
    run.fix();
    assert_eq!(run.ask("cria").unwrap().stop, Stop::Finished);
    assert!(run.root.join("novo.py").exists());
    assert!(run.events.contains(&Event::TextReplaced(String::new())), "the false answer leaves the screen");
    let seen = run.script.seen.lock().unwrap();
    assert!(seen[1].last().unwrap().content.contains("nothing was done"));
    assert_eq!(*run.script.must_act.lock().unwrap(), [false, true, false]);
}

#[test]
fn the_person_is_warned_when_the_model_insists() {
    let read = || call("read_file", json!({"path": "calc.py"}));
    let mut run = Run::new(vec![read(), say("Criei tudo."), say("Criei tudo sim."), say("ok")], 8192);
    assert_eq!(run.ask("cria").unwrap().stop, Stop::NothingDone);
    run.ask("e agora?").unwrap();
    let seen = run.script.seen.lock().unwrap();
    let last = &seen[3];
    assert!(last[1].content.contains("still not done: cria") && last[1].content.ends_with("e agora?"));
    assert!(!last.iter().any(|message| message.content.contains("Criei")), "the model must not learn from it");
}

#[test]
fn nobody_tells_the_result_of_tests_that_did_not_run() {
    let run_it = |command: &str| call("run_command", json!({"command": command}));
    let claim = || say("Está certo: os testes passam.");
    let mut run = Run::new(vec![claim(), run_it("python -m unittest discover -s tests"), claim()], 8192);
    assert_eq!(run.ask("está certo?").unwrap().stop, Stop::Finished);
    assert!(run.script.seen.lock().unwrap()[1].last().unwrap().content.contains("Nothing ran"));

    let mut run = Run::new(vec![run_it("ls tests"), claim(), claim()], 8192);
    assert_eq!(run.ask("está certo?").unwrap().stop, Stop::NotTested);
    // Kern itself ran them after the edit.
    let mut run = Run::new(vec![edit("n * 3", "n * 2"), claim()], 8192);
    assert_eq!(run.ask("conserta").unwrap().stop, Stop::Finished);
}

#[test]
fn false_answers_of_an_old_conversation_are_not_copied() {
    let create = call("write_file", json!({"path": "novo.py", "content": "x = 1\n"}));
    let mut run = Run::new(vec![say("Criei outra vez."), create, say("Pronto.")], 8192);
    run.fix();
    run.agent.set_history(vec![Exchange::new("nome?", "Kern."), Exchange::new("cria", "Criei novo.py.")]);
    run.ask("cria de novo").unwrap();
    let seen = run.script.seen.lock().unwrap();
    assert!(!seen[1].iter().any(|message| message.content.contains("Criei")));
    assert!(seen[1].iter().any(|message| message.content == "Kern."));
}

#[test]
fn work_from_an_earlier_request_can_be_mentioned() {
    let create = call("write_file", json!({"path": "novo.py", "content": "x = 1\n"}));
    let replies = vec![create, say("Criei novo.py."), say("Criei na raiz."), say("Criei na raiz, em novo.py.")];
    let mut run = Run::new(replies, 8192);
    run.fix();
    run.ask("cria").unwrap();
    assert_eq!(run.ask("onde?").unwrap().stop, Stop::Finished);
    assert!(!run.script.must_act.lock().unwrap().contains(&true));
}

#[test]
fn a_copy_of_the_previous_answer_is_asked_again_once() {
    let long = "Preciso saber mais sobre o projeto antes de seguir. ".repeat(3);
    let mut run = Run::new(vec![say(&long), say(&long), say("Entendi, vou seguir.")], 8192);
    run.ask("um").unwrap();
    assert_eq!(run.ask("dois").unwrap().text, "Entendi, vou seguir.");
    let mut run = Run::new(vec![say(&long), say(&long), say(&long)], 8192);
    run.ask("um").unwrap();
    assert_eq!(run.ask("dois").unwrap().text, long.trim());
}

#[test]
fn the_short_form_of_an_old_call_never_becomes_a_file() {
    let content = "# Plano [1100 characters in total]";
    let mut run = Run::new(vec![call("write_file", json!({"path": "p.md", "content": content})), say("ok")], 8192);
    run.ask("cria").unwrap();
    assert!(!run.root.join("p.md").exists());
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
    run.ask("oi").unwrap();
    let before = run.script.tools.lock().unwrap().len();
    for name in ["one", "two", "three"] {
        run.agent.tools().extras().add(Arc::new(Outside { name, description: "palavra ".repeat(300) }));
    }
    run.ask("oi").unwrap();
    let sent = run.script.tools.lock().unwrap().clone();
    assert_eq!(sent[before..], ["load_extra", "use_extra"], "however many there are");
}

#[test]
fn a_project_inside_a_folder_is_checked_after_an_edit() {
    let write = |code: &str| call("write_file", json!({"path": "backend/src/lib.rs", "content": code}));
    let right = "pub fn one() -> u8 {\n    1\n}\n";
    let mut run = Run::new(
        vec![write("pub fn one() -> u8 {\n    \"1\"\n}\n"), say("Pronto."), write(right), say("Corrigido.")],
        8192,
    );
    run.fix();
    fs::create_dir_all(run.root.join("backend/src")).unwrap();
    fs::write(run.root.join("backend/Cargo.toml"), "[package]\nname = \"one\"\nversion = \"0.1.0\"\n[workspace]\n")
        .unwrap();
    assert_eq!(run.ask("cria").unwrap().text, "Corrigido.");
    let seen = run.script.seen.lock().unwrap();
    let failure = &seen[2].last().unwrap().content;
    assert!(failure.contains("E0308"), "{failure}");
    assert!(run.agent.report().verification.as_ref().is_some_and(|check| check.ok));
}

#[test]
fn the_prompt_only_changes_when_the_person_changes_it() {
    let mut run = Run::new(vec![say("Oi."), say("Oi de novo."), say("E aí.")], 8192);
    run.fix();
    run.ask("oi").unwrap();
    // A project that shows up in the middle would make the model read everything again.
    fs::write(run.root.join("go.mod"), "module x\n").unwrap();
    run.ask("oi oi").unwrap();
    *run.about.lock().unwrap() = "How to talk to this user:\nBe direct.".into();
    run.ask("e aí").unwrap();
    let seen = run.script.seen.lock().unwrap();
    let system = |turn: usize| seen[turn][0].content.clone();
    assert_eq!(system(0), system(1));
    assert_eq!(system(2), format!("{}\n\nHow to talk to this user:\nBe direct.", system(0)));
}

#[test]
fn undoing_and_redoing_an_edit_is_a_circle() {
    let mut replies: Vec<Reply> =
        (0..40).map(|n| if n % 2 == 0 { edit("n * 3", "n * 4") } else { edit("n * 4", "n * 3") }).collect();
    replies.push(say("Não consegui."));
    let mut run = Run::new(replies, 8192);
    assert_eq!(run.ask("conserte").unwrap().stop, Stop::Repeating);
    assert!(run.calls_left() > 25, "{}", run.calls_left());
}

#[test]
fn reading_what_left_the_window_is_not_a_circle() {
    let names = ["a.txt", "b.txt", "c.txt", "d.txt"];
    let mut replies: Vec<Reply> = (0..20).map(|n| call("read_file", json!({"path": names[n % 4]}))).collect();
    replies.push(say("Li tudo."));
    let mut run = Run::new(replies, 8192);
    run.fix();
    for name in names {
        fs::write(run.root.join(name), format!("{name}\n").repeat(1000)).unwrap();
    }
    assert_eq!(run.ask("leia").unwrap().stop, Stop::Finished);
}

#[test]
fn reading_the_same_forever_is_a_circle_even_with_a_full_window() {
    let names = ["a.txt", "b.txt", "c.txt", "d.txt"];
    let mut replies: Vec<Reply> = (0..60).map(|n| call("read_file", json!({"path": names[n % 4]}))).collect();
    replies.push(say("Li tudo."));
    let mut run = Run::new(replies, 8192);
    run.fix();
    for name in names {
        fs::write(run.root.join(name), format!("{name}\n").repeat(1000)).unwrap();
    }
    assert_eq!(run.ask("leia").unwrap().stop, Stop::Repeating);
    assert!(run.calls_left() > 30, "{}", run.calls_left());
}

/// Different edits can still go around the same contents.
#[test]
fn coming_back_to_an_earlier_content_is_not_progress() {
    let back_and_forth = [("n * 3", "n * 4"), ("* 4", "* 3"), ("return n * 3", "return n * 4"), ("n * 4", "n * 3")];
    let mut replies: Vec<Reply> = (0..40).map(|n| edit(back_and_forth[n % 4].0, back_and_forth[n % 4].1)).collect();
    replies.push(say("Não consegui."));
    let mut run = Run::new(replies, 8192);
    assert_eq!(run.ask("conserte").unwrap().stop, Stop::Repeating);
    assert!(run.calls_left() > 25, "{}", run.calls_left());
}

/// Another order makes the server read the call again, and shows the model a call that it did not write.
#[test]
fn a_call_goes_back_in_the_order_it_was_written() {
    let mut run = Run::new(vec![edit("n * 3", "n * 2"), say("Pronto.")], 8192);
    run.ask("conserte").unwrap();
    let seen = run.script.seen.lock().unwrap();
    let sent = &seen[1].iter().find_map(|message| message.tool_calls.first()).unwrap().function.arguments;
    assert_eq!(sent, r#"{"path":"calc.py","old_text":"n * 3","new_text":"n * 2"}"#);
}

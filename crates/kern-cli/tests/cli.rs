//! The real `kern` binary against a scripted model server.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};
use std::thread;

use serde_json::{Value, json};

/// Answers each chat request with the next event and any other request with 404.
fn model(replies: Vec<Value>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let asked = Arc::new(Mutex::new(Vec::new()));
    let bodies = asked.clone();
    thread::spawn(move || {
        let mut replies = replies.into_iter();
        for stream in listener.incoming().flatten() {
            answer(stream, &mut replies, &bodies);
        }
    });
    (url, asked)
}

fn answer(mut stream: TcpStream, replies: &mut impl Iterator<Item = Value>, asked: &Mutex<Vec<String>>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let (mut head, mut length) = (String::new(), 0);
    while reader.read_line(&mut head).unwrap() > 2 {
        let line = head.lines().last().unwrap().to_lowercase();
        if let Some(value) = line.strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
    }
    let mut sent = vec![0; length];
    reader.read_exact(&mut sent).unwrap();
    let (status, body) = if head.starts_with("POST /v1/chat/completions") {
        asked.lock().unwrap().push(String::from_utf8(sent).unwrap());
        let delta = replies.next().expect("the model was asked too many times");
        (
            "200 OK",
            format!("data: {}\n\ndata: [DONE]\n\n", json!({"choices": [{"delta": delta, "finish_reason": "stop"}]})),
        )
    } else {
        ("404 Not Found", String::new())
    };
    let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
}

fn write_call(path: &str, content: &str) -> Value {
    let arguments = json!({"path": path, "content": content}).to_string();
    json!({"tool_calls": [{"index": 0, "id": "1", "function": {"name": "write_file", "arguments": arguments}}]})
}

fn kern(home: &Path, project: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kern"))
        .arg("-C")
        .arg(project)
        .args(args)
        .envs(["HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "APPDATA", "LOCALAPPDATA"].map(|key| (key, home)))
        .output()
        .unwrap()
}

fn folders() -> (tempfile::TempDir, tempfile::TempDir) {
    (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap())
}

#[test]
fn a_run_writes_reports_in_json_and_can_be_undone() {
    let (home, project) = folders();
    let (url, _) = model(vec![write_call("ola.txt", "oi\n"), json!({"content": "Criei o arquivo."})]);
    let output = kern(home.path(), project.path(), &["--url", &url, "run", "--write", "--json", "-m", "cria ola.txt"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!((&report["answer"], &report["files_changed"]), (&json!("Criei o arquivo."), &json!(["ola.txt"])));
    assert_eq!(fs::read_to_string(project.path().join("ola.txt")).unwrap(), "oi\n");

    assert!(kern(home.path(), project.path(), &["undo"]).status.success());
    assert!(!project.path().join("ola.txt").exists());
}

#[test]
fn a_run_goes_on_with_the_latest_conversation_only_when_asked() {
    let (home, project) = folders();
    let (url, asked) = model((2..8).map(|n| json!({"content": format!("resposta {}", n / 2)})).collect());
    let run = |options: &[&str], task: &str| {
        let output = kern(home.path(), project.path(), &[&["--url", &url, "run", "-m", task], options].concat());
        assert!(output.status.success(), "{output:?}");
    };
    run(&["--continue"], "primeira");
    run(&["-c"], "segunda");
    run(&[], "terceira");
    // Between them Kern asks whether the answer claims something that was not done.
    let asked: Vec<String> = asked.lock().unwrap().iter().step_by(2).cloned().collect();
    assert!(asked[1].contains("primeira") && asked[1].contains("resposta 1"));
    assert!(!asked[2].contains("primeira") && !asked[2].contains("segunda"));
}

#[test]
fn a_run_knows_the_saved_requests() {
    let (home, project) = folders();
    fs::create_dir_all(project.path().join(".kern/commands")).unwrap();
    fs::write(project.path().join(".kern/commands/olhar.md"), "Look at $1 closely").unwrap();
    for (task, sent) in
        [("/olhar a.py", "Look at a.py closely"), ("/init", "KERN.md"), ("/tmp tem o quê?", "/tmp tem o")]
    {
        let (url, asked) = model(vec![json!({"content": "ok"}); 2]);
        assert!(kern(home.path(), project.path(), &["--url", &url, "run", "-m", task]).status.success());
        assert!(asked.lock().unwrap()[0].contains(sent), "{task}");
    }
}

#[test]
fn files_outside_the_allowed_list_stay_untouched() {
    let (home, project) = folders();
    let (url, _) = model(vec![write_call("b.txt", "x"), json!({"content": "Não pude."})]);
    let args = ["--url", &url, "run", "--write", "--only", "a.txt", "--json", "-m", "x"];
    let report: Value = serde_json::from_slice(&kern(home.path(), project.path(), &args).stdout).unwrap();
    assert_eq!(report["denied"], json!(["edit b.txt"]));
    assert!(!project.path().join("b.txt").exists());
}

#[test]
fn a_missing_model_is_explained() {
    let (home, project) = folders();
    let output = kern(home.path(), project.path(), &["--url", "http://127.0.0.1:9", "run", "-m", "oi"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("kern status"));
}

//! The sandbox with real processes. Without bubblewrap there is nothing to test, except where `KERN_NEEDS_SANDBOX` says
//! that it must be there.
#![cfg(target_os = "linux")]

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kern_llm::{Cancel, ToolCall};
use kern_tools::{Access, Approval, Sandbox, Status, ToolResult, Toolbox, sandbox_available};
use serde_json::json;

struct Setup {
    folder: tempfile::TempDir,
    tools: Toolbox,
    asked: Arc<Mutex<Vec<Approval>>>,
}

/// Approves everything, except internet.
fn setup() -> Option<Setup> {
    if !sandbox_available() {
        assert!(std::env::var_os("KERN_NEEDS_SANDBOX").is_none(), "bubblewrap does not work here");
        return None;
    }
    let folder = tempfile::tempdir().unwrap();
    let (root, data) = (folder.path().join("app"), folder.path().join("data"));
    fs::create_dir_all(root.join(".git/hooks")).unwrap();
    fs::write(root.join(".git/config"), "").unwrap();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&asked);
    let approver = move |request: &Approval| {
        log.lock().unwrap().push(request.clone());
        !matches!(request, Approval::Internet { .. })
    };
    let mut tools = Toolbox::new(&root, &data, Access::Full, Arc::new(approver)).unwrap();
    tools.set_sandbox(Sandbox::open(&data, &[]).unwrap());
    Some(Setup { folder, tools, asked })
}

impl Setup {
    fn run(&mut self, command: &str) -> ToolResult {
        self.run_until(command, &Cancel::default())
    }

    fn run_until(&mut self, command: &str, cancel: &Cancel) -> ToolResult {
        let arguments = json!({ "command": command }).to_string();
        self.tools.run(&ToolCall::parse("1", "run_command", &arguments), cancel)
    }
}

#[test]
fn a_command_changes_the_project_and_nothing_else() {
    let Some(mut setup) = setup() else { return };
    assert!(setup.run("touch new.txt").text.contains("exit code 0"));
    assert!(setup.folder.path().join("app/new.txt").exists());

    let outside = setup.folder.path().join("stolen");
    setup.run(&format!("cp new.txt {}", outside.display()));
    assert!(!outside.exists());
    let result = setup.run("touch /usr/kern-test");
    assert!(result.text.contains("only write inside the project"), "{}", result.text);
    // What runs later, outside, stays as it was.
    for later in [".git/hooks/pre-commit", ".git/config"] {
        assert!(!setup.run(&format!("cp new.txt {later}")).text.contains("exit code 0"), "{later}");
    }
    setup.run("mv .git old");
    setup.run("mv .git/hooks .git/old");
    assert!(setup.folder.path().join("app/.git/hooks").is_dir());
    assert!(!setup.folder.path().join("app/old").exists());
}

#[test]
fn the_home_folder_is_another_one_that_stays_between_commands() {
    let Some(mut setup) = setup() else { return };
    let home = std::env::home_dir().unwrap();
    let mine = tempfile::Builder::new().prefix("kern-secret-").tempfile_in(&home).unwrap();
    let result = setup.run(&format!("ls -A {}", home.display()));
    assert_eq!(result.status, Status::Done);
    assert!(!result.text.contains("kern-secret-"), "{}", result.text);

    let cache = home.join("kern-test-cache");
    setup.run(&format!("touch {}", cache.display()));
    assert!(!cache.exists());
    assert!(setup.run(&format!("ls {}", cache.display())).text.contains("exit code 0"));
    drop(mine);
}

#[test]
fn internet_needs_its_own_yes() {
    let Some(mut setup) = setup() else { return };
    fs::write(
        setup.folder.path().join("app/get.py"),
        "import urllib.request\nurllib.request.urlopen('http://example.com')\n",
    )
    .unwrap();
    let result = setup.run("python get.py");
    assert!(result.text.contains("did not allow it"), "{}", result.text);
    let asked = setup.asked.lock().unwrap();
    assert!(
        matches!(&asked[..], [Approval::Command { .. }, Approval::Internet { command }] if command == "python get.py")
    );
}

#[test]
fn the_switch_gives_internet_from_the_start() {
    let Some(mut setup) = setup() else { return };
    let outside = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let reach = format!(
        "import socket\nsocket.create_connection(('127.0.0.1', {}), 5)\n",
        outside.local_addr().unwrap().port()
    );
    fs::write(setup.folder.path().join("app/reach.py"), reach).unwrap();
    assert!(!setup.run("python reach.py").text.contains("exit code 0"));
    setup.tools.set_internet(Arc::new(true.into()));
    assert!(setup.run("python reach.py").text.contains("exit code 0"));
    assert!(!setup.asked.lock().unwrap().iter().any(|request| matches!(request, Approval::Internet { .. })));
}

#[test]
fn stopping_reaches_what_runs_inside() {
    let Some(mut setup) = setup() else { return };
    // Its own session, which is how a program escapes from a group that is being stopped.
    fs::write(
        setup.folder.path().join("app/stay.py"),
        "import subprocess, time\nsubprocess.Popen(['sh', '-c', 'sleep 2; touch late'], start_new_session=True)\ntime.sleep(30)\n",
    )
    .unwrap();
    let cancel = Cancel::default();
    let other = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(700));
        other.cancel();
    });
    let started = Instant::now();
    setup.run_until("python stay.py", &cancel);
    assert!(started.elapsed() < Duration::from_secs(2));
    std::thread::sleep(Duration::from_millis(2300));
    assert!(!PathBuf::from(setup.folder.path()).join("app/late").exists());
}

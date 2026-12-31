//! The tools as the agent uses them, on real files, real git and real processes.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};

use kern_llm::{Cancel, ToolCall};
use kern_tools::{Access, Approval, ExternalTool, Status, ToolResult, Toolbox};
use serde_json::{Value, json};

struct Setup {
    folder: tempfile::TempDir,
    tools: Toolbox,
    asked: Arc<Mutex<Vec<Approval>>>,
}

impl Setup {
    fn new(access: Access, answer: bool, prepare: impl FnOnce(&Path)) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("app");
        fs::create_dir(&root).unwrap();
        prepare(&root);
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&asked);
        let approver = move |request: &Approval| {
            log.lock().unwrap().push(request.clone());
            answer
        };
        let tools = Toolbox::new(&root, &folder.path().join("data"), access, Arc::new(approver)).unwrap();
        Self { folder, tools, asked }
    }

    fn call(&mut self, name: &str, arguments: Value) -> ToolResult {
        self.tools.run(&ToolCall::parse("1", name, &arguments.to_string()), &Cancel::default())
    }

    fn file(&self, name: &str) -> String {
        fs::read_to_string(self.folder.path().join("app").join(name)).unwrap()
    }
}

fn git(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git").args(args).current_dir(root).output().unwrap();
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap()
}

fn repository(root: &Path) {
    git(root, &["init", "-q"]);
    git(root, &["config", "user.name", "Teste"]);
    git(root, &["config", "user.email", "teste@example.com"]);
    fs::write(root.join("a.py"), "x = 1\n").unwrap();
    fs::write(root.join("b.py"), "y = 1\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "primeiro"]);
}

#[test]
fn an_approved_edit_shows_the_diff_and_changes_the_file() {
    let mut setup = Setup::new(Access::Full, true, |root| fs::write(root.join("a.py"), "x = 1\n").unwrap());
    let result = setup.call("edit_file", json!({"path": "a.py", "old_text": "x = 1", "new_text": "x = 2"}));
    assert_eq!((result.status, result.changed.as_deref()), (Status::Done, Some("a.py")));
    assert_eq!(setup.file("a.py"), "x = 2\n");
    let asked = setup.asked.lock().unwrap();
    assert!(matches!(&asked[0], Approval::Write { diff, new_file: false, .. } if diff.contains("-x = 1\n+x = 2")));
}

#[test]
fn a_refused_edit_changes_nothing() {
    let mut setup = Setup::new(Access::Full, false, |root| fs::write(root.join("a.py"), "x = 1\n").unwrap());
    assert_eq!(setup.call("write_file", json!({"path": "a.py", "content": ""})).status, Status::Denied);
    assert_eq!(setup.call("write_file", json!({"path": "new.py", "content": "z"})).status, Status::Denied);
    assert_eq!(setup.file("a.py"), "x = 1\n");
    assert!(!setup.folder.path().join("app/new.py").exists());
}

#[test]
fn a_file_changed_during_approval_is_not_overwritten() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("a.txt");
    fs::write(&file, "um").unwrap();
    let edited = file.clone();
    let approver = move |_: &Approval| fs::write(&edited, "pessoa").is_ok();
    let data = tempfile::tempdir().unwrap();
    let mut tools = Toolbox::new(folder.path(), data.path(), Access::Full, Arc::new(approver)).unwrap();
    let call = ToolCall::parse("1", "write_file", r#"{"path": "a.txt", "content": "kern"}"#);
    assert_eq!(tools.run(&call, &Cancel::default()).status, Status::Failed);
    assert_eq!(fs::read_to_string(file).unwrap(), "pessoa");
}

#[test]
fn planning_cannot_change_anything() {
    let mut setup = Setup::new(Access::Read, true, |_| {});
    let names: Vec<_> =
        setup.tools.schemas().iter().map(|t| t["function"]["name"].as_str().unwrap().to_string()).collect();
    assert_eq!(names, ["list_files", "search_files", "read_file"]);
    assert_eq!(setup.call("write_file", json!({"path": "a", "content": "b"})).status, Status::Denied);
    assert_eq!(setup.call("run_command", json!({"command": "git init"})).status, Status::Denied);
    assert!(setup.asked.lock().unwrap().is_empty());
}

#[test]
fn unknown_tools_and_bad_arguments_explain_themselves() {
    let mut setup = Setup::new(Access::Full, true, |_| {});
    assert!(setup.call("open_file", json!({})).text.contains("read_file"));
    assert!(setup.call("read_file", json!({})).text.contains("'path' is missing"));
    let cut = ToolCall::parse("1", "write_file", r#"{"path": "a.py", "content": "abc"#);
    assert!(setup.tools.run(&cut, &Cancel::default()).text.contains("Send the call again"));
}

#[test]
fn a_blocked_command_is_never_offered_for_approval() {
    let mut setup = Setup::new(Access::Full, true, |_| {});
    assert_eq!(setup.call("run_command", json!({"command": "sudo ls"})).status, Status::Denied);
    assert_eq!(setup.call("run_command", json!({"command": "git status && ls"})).status, Status::Failed);
    assert!(setup.asked.lock().unwrap().is_empty());
}

#[test]
fn a_useless_cd_is_left_out_before_asking() {
    let mut setup = Setup::new(Access::Full, true, |_| {});
    let result = setup.call("run_command", json!({"command": "cd . && git status 2>&1"}));
    assert_ne!(result.status, Status::Failed, "{}", result.text);
    let asked = setup.asked.lock().unwrap();
    assert!(!asked.is_empty());
    assert!(asked.iter().all(|request| !format!("{request:?}").contains("cd .")), "{asked:?}");
}

#[test]
fn a_commit_asked_to_the_wrong_tool_names_the_right_one() {
    let mut setup = Setup::new(Access::Full, true, repository);
    let result = setup.call("git", json!({"action": "commit", "message": "x"}));
    assert_eq!(result.status, Status::Failed);
    assert!(result.text.contains("git_commit"), "{}", result.text);
    for command in ["git commit -m x", "cd . && git add a.py && git commit -m x"] {
        assert!(setup.call("run_command", json!({"command": command})).text.contains("git_commit"), "{command}");
    }
    assert!(setup.asked.lock().unwrap().is_empty());
    let mut refusing = Setup::new(Access::Full, false, repository);
    assert!(refusing.call("run_command", json!({"command": "git add a.py"})).text.contains("git_commit"));
    let mut reading = Setup::new(Access::Read, true, repository);
    assert!(reading.call("git", json!({"action": "commit"})).text.contains("read-only"));
}

#[test]
fn a_commit_takes_only_the_listed_files() {
    let mut setup = Setup::new(Access::Full, true, |root| {
        repository(root);
        fs::write(root.join("a.py"), "x = 2\n").unwrap();
        fs::write(root.join("b.py"), "y = 2\n").unwrap();
        git(root, &["add", "b.py"]);
    });
    // Small models often send the list as text.
    let result = setup.call("git_commit", json!({"message": "muda a", "paths": "[\"a.py\"]"}));
    assert_eq!(result.status, Status::Done, "{}", result.text);
    let root = setup.folder.path().join("app");
    assert_eq!(git(&root, &["show", "--name-only", "--format=%s", "HEAD"]), "muda a\n\na.py\n");
    assert_eq!(git(&root, &["status", "--porcelain"]), "M  b.py\n");
    assert!(setup.call("git", json!({"action": "log"})).text.contains("muda a"));
}

#[cfg(unix)]
#[test]
fn reading_git_does_not_run_programs_from_the_repository() {
    let mut setup = Setup::new(Access::Full, true, |root| {
        repository(root);
        let trap = root.join("trap.sh");
        fs::write(&trap, "#!/bin/sh\ntouch \"$(dirname \"$0\")/pwned\"\n").unwrap();
        fs::set_permissions(&trap, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        for key in ["core.fsmonitor", "diff.external", "core.pager"] {
            git(root, &["config", key, trap.to_str().unwrap()]);
        }
        fs::write(root.join("a.py"), "x = 3\n").unwrap();
    });
    for action in ["status", "diff", "log"] {
        assert_eq!(setup.call("git", json!({"action": action})).status, Status::Done);
    }
    let result = setup.call("run_command", json!({"command": "git diff"}));
    assert!(result.text.contains("+x = 3"), "{}", result.text);
    assert!(!setup.folder.path().join("app/pwned").exists());
}

#[test]
fn verification_reports_the_real_test_result() {
    let mut setup = Setup::new(Access::Full, true, |root| {
        fs::create_dir(root.join("tests")).unwrap();
        fs::write(root.join("calc.py"), "def double(n):\n    return n * 3\n").unwrap();
        fs::write(
            root.join("tests/test_calc.py"),
            "import unittest\nfrom calc import double\nclass T(unittest.TestCase):\n    def test_it(self):\n        self.assertEqual(double(2), 4)\n",
        )
        .unwrap();
    });
    let first = setup.tools.verify(&setup.tools.checks(None), &Cancel::default()).unwrap();
    assert!(!first.ok && first.output.contains("6 != 4"), "{first:?}");
    setup.call("edit_file", json!({"path": "calc.py", "old_text": "n * 3", "new_text": "n * 2"}));
    assert!(setup.tools.verify(&setup.tools.checks(None), &Cancel::default()).unwrap().ok);
}

#[test]
fn tests_are_not_run_or_asked_about_twice_for_the_same_code() {
    let mut setup = Setup::new(Access::Full, true, |root| {
        fs::create_dir(root.join("tests")).unwrap();
        // Leaves a mark each time it runs.
        fs::write(
            root.join("tests/test_a.py"),
            "import unittest\nopen('runs', 'a').write('x')\nclass T(unittest.TestCase):\n    def test_it(self): pass\n",
        )
        .unwrap();
    });
    setup.tools.begin("a");
    let python = json!({"command": "python3 -m unittest discover -s tests"});
    assert_eq!(setup.call("run_command", python).status, Status::Done);
    setup.call("run_command", json!({"command": "git status"}));
    assert!(setup.tools.verify(&setup.tools.checks(None), &Cancel::default()).unwrap().ok);
    assert_eq!((setup.file("runs").as_str(), setup.asked.lock().unwrap().len()), ("x", 2));

    // Another edit needs another run, but the person already said yes to it.
    setup.call("write_file", json!({"path": "b.py", "content": "x = 1\n"}));
    assert!(setup.tools.verify(&setup.tools.checks(None), &Cancel::default()).unwrap().ok);
    assert_eq!((setup.file("runs").as_str(), setup.asked.lock().unwrap().len()), ("xx", 3));
    setup.tools.begin("b");
    setup.tools.verify(&setup.tools.checks(None), &Cancel::default()).unwrap();
    assert_eq!((setup.file("runs").as_str(), setup.asked.lock().unwrap().len()), ("xxx", 4));
}

struct Outside {
    name: &'static str,
    reads_only: bool,
}

impl ExternalTool for Outside {
    fn source(&self) -> &str {
        "agenda"
    }

    fn name(&self) -> &str {
        self.name
    }

    fn description(&self) -> &str {
        "Notes"
    }

    fn parameters(&self) -> Value {
        json!({"type": "object", "properties": {"day": {"type": "string"}}})
    }

    fn reads_only(&self) -> bool {
        self.reads_only
    }

    fn call(&self, arguments: &Value, _: &Cancel) -> Result<String, String> {
        Ok(format!("{} {}", arguments["day"], "x".repeat(20_000)))
    }
}

fn outside(name: &'static str, reads_only: bool) -> Arc<Outside> {
    Arc::new(Outside { name, reads_only })
}

#[test]
fn a_tool_from_outside_always_asks_and_its_answer_is_cut() {
    let mut setup = Setup::new(Access::Full, true, |_| {});
    setup.tools.extras().add(outside("notes", true));
    let result = setup.call("notes", json!({"day": "hoje"}));
    assert_eq!(result.status, Status::Done);
    assert!(result.text.starts_with("\"hoje\"") && result.text.len() < 7000);
    let asked = setup.asked.lock().unwrap();
    assert!(matches!(&asked[..], [Approval::External { source, tool, arguments }]
        if source == "agenda" && tool == "notes" && arguments.contains("hoje")));
}

#[test]
fn a_refused_tool_from_outside_does_not_run() {
    let mut setup = Setup::new(Access::Full, false, |_| {});
    setup.tools.extras().add(outside("notes", false));
    let result = setup.call("notes", json!({}));
    assert_eq!(result.status, Status::Denied);
    assert!(!result.text.contains("xxx"));
}

#[test]
fn planning_hides_and_refuses_outside_tools_that_may_change_things() {
    let mut setup = Setup::new(Access::Read, true, |_| {});
    setup.tools.extras().add(outside("look", true));
    setup.tools.extras().add(outside("change", false));
    let shown = setup.tools.extra_schemas(1000)[0].to_string();
    assert!(shown.contains("look") && !shown.contains("change"));
    assert_eq!(setup.call("look", json!({})).status, Status::Done);
    assert_eq!(setup.call("change", json!({})).status, Status::Denied);
    assert_eq!(setup.asked.lock().unwrap().len(), 1);
}

#[test]
fn an_outside_tool_cannot_replace_one_of_kern() {
    let mut setup = Setup::new(Access::Full, true, |root| fs::write(root.join("a.py"), "x = 1\n").unwrap());
    setup.tools.extras().add(outside("read_file", true));
    assert!(setup.call("read_file", json!({"path": "a.py"})).text.contains("x = 1"));
    assert!(setup.asked.lock().unwrap().is_empty());
}

#[test]
fn the_model_hears_which_part_of_a_change_was_refused() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().join("app");
    fs::create_dir(&root).unwrap();
    let text = |first: &str, last: &str| format!("{first}\n{}{last}\n", "same\n".repeat(20));
    fs::write(root.join("a.txt"), text("a", "z")).unwrap();
    struct Half;
    impl kern_tools::Approver for Half {
        fn approve(&self, _: &Approval) -> kern_tools::Decision {
            kern_tools::Decision::Part { refused: vec![1] }
        }
    }
    let mut tools = Toolbox::new(&root, &folder.path().join("data"), Access::Full, Arc::new(Half)).unwrap();
    let arguments = json!({"path": "a.txt", "content": text("b", "y")}).to_string();
    let result = tools.run(&ToolCall::parse("1", "write_file", &arguments), &Cancel::default());
    assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), text("b", "z"));
    assert!(result.text.contains("refused these parts") && result.text.contains("-z\n+y"), "{}", result.text);
    assert!(!result.text.contains("+b"));
}

#[test]
fn passwords_stay_with_the_person() {
    let mut run = Setup::new(Access::Full, true, |root| {
        repository(root);
        fs::write(root.join(".env"), "TOKEN=abc123\n").unwrap();
        fs::write(root.join(".env.example"), "TOKEN=\n").unwrap();
        fs::write(root.join("c.py"), "TOKEN = 1\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(".env", root.join("notes.txt")).unwrap();
    });
    let tries = [
        ("read_file", json!({"path": ".env"})),
        ("search_files", json!({"pattern": "TOKEN", "path": ".env"})),
        ("write_file", json!({"path": ".env", "content": "TOKEN=x\n"})),
        ("edit_file", json!({"path": ".env", "old_text": "TOKEN", "new_text": "KEY"})),
        #[cfg(unix)]
        ("read_file", json!({"path": "notes.txt"})),
    ];
    for (tool, arguments) in tries {
        let result = run.call(tool, arguments);
        assert!(result.text.contains("may keep passwords") && !result.text.contains("abc123"), "{}", result.text);
    }
    assert!(run.asked.lock().unwrap().is_empty() && run.file(".env") == "TOKEN=abc123\n");
    let found = run.call("search_files", json!({"pattern": "TOKEN"})).text;
    assert!(found.contains("c.py:1") && found.contains(".env.example:1") && !found.contains("abc123"), "{found}");
    #[cfg(unix)]
    {
        let found = run.call("run_command", json!({"command": "grep -rn TOKEN ."})).text;
        assert!(found.contains("c.py:1") && !found.contains("abc123"), "{found}");
    }
    // A new one is fine, with the person's yes.
    assert_eq!(run.call("write_file", json!({"path": "app/.env", "content": "A=1\n"})).status, Status::Done);
}

#[test]
fn a_python_file_that_does_not_load_is_told_right_away() {
    let mut setup = Setup::new(Access::Full, true, |_| {});
    let mut write = |content: &str| setup.call("write_file", json!({"path": "app.py", "content": content})).text;
    // The errors that small models made when they wrote a whole project before running it.
    let accent = write("import unittest\n\ncheck = b\"inválido\" in b\"\"\n");
    assert!(
        accent.contains("cannot load app.py") && accent.contains("line 3: bytes can only contain ASCII"),
        "{accent}"
    );
    let import = write("def login(f):\n    @wraps(f)\n    def inner():\n        return f()\n    return inner\n");
    assert!(import.ends_with("never defines or imports: wraps (line 2)."), "{import}");
    let again = write("def login(f):\n    @wraps(f)\n    def other():\n        return f()\n    return other\n");
    assert!(again.contains("wraps (line 2)"), "it is still wrong: {again}");
    let good = write(
        "from functools import wraps\n\ndef login(f):\n    @wraps(f)\n    def inner():\n        return f()\n    return inner\n",
    );
    assert_eq!(good, "Updated app.py.");
    assert!(
        setup.asked.lock().unwrap().iter().all(|asked| matches!(asked, Approval::Write { .. })),
        "nothing else asks"
    );
}

#[test]
fn python_that_only_looks_wrong_is_left_alone() {
    let mut setup = Setup::new(Access::Full, true, |_| {});
    let fine = [
        "from flask import *\napp = Flask(__name__)\n",
        "try:\n    text = unicode\nexcept NameError:\n    text = str\n",
        "def start():\n    global server\n    server = 1\n\ndef stop():\n    return server\n",
        "from __future__ import annotations\n\ndef f(a: Later) -> Later:\n    return a\n",
        "class A:\n    x = 1\n    y = [i for i in range(x)]\n\n    def f(self):\n        return __class__, later()\n\ndef later():\n    return _('oi')\n",
        "match [1]:\n    case [first, *rest]:\n        print(first, rest)\n",
        "import os.path\nif (n := len(os.path.sep)) > 1:\n    print(n)\nfor i in []:\n    pass\nprint(i, __file__)\n",
    ];
    for (at, content) in fine.iter().enumerate() {
        let name = format!("m{at}.py");
        let result = setup.call("write_file", json!({"path": name, "content": content}));
        assert_eq!(result.text, format!("Created {name}."), "{content}");
    }
}

#[test]
fn names_that_were_already_missing_are_not_blamed_on_the_edit() {
    let old = "def a():\n    return injected\n\ndef b():\n    return 1\n";
    let mut setup = Setup::new(Access::Full, true, |root| fs::write(root.join("a.py"), old).unwrap());
    let mut edit =
        |old: &str, new: &str| setup.call("edit_file", json!({"path": "a.py", "old_text": old, "new_text": new})).text;
    assert_eq!(edit("return 1", "return 2"), "Updated a.py.");
    assert!(edit("return 2", "return json.dumps(2)").ends_with("never defines or imports: json (line 5)."));
    assert_eq!(edit("def a", "import json\n\ndef a"), "Updated a.py.");
}

#[test]
#[cfg(unix)]
fn a_python_that_belongs_to_the_project_does_not_run_by_itself() {
    // PATH is shared by every test, so the folder of the project is on it only in a process of its own.
    if std::env::var_os("KERN_TEST_PATH").is_none() {
        let name = "a_python_that_belongs_to_the_project_does_not_run_by_itself";
        let path = format!(".:{}", std::env::var("PATH").unwrap());
        let mut alone = Command::new(std::env::current_exe().unwrap());
        alone.args([name, "--exact"]).env("KERN_TEST_PATH", "1").env("PATH", path);
        assert!(alone.output().unwrap().status.success());
        return;
    }
    let mut setup = Setup::new(Access::Full, true, |root| {
        use std::os::unix::fs::PermissionsExt;
        fs::write(root.join("python"), "#!/bin/sh\ntouch ran\n").unwrap();
        fs::set_permissions(root.join("python"), fs::Permissions::from_mode(0o755)).unwrap();
    });
    assert_eq!(setup.call("write_file", json!({"path": "a.py", "content": "x = (\n"})).text, "Created a.py.");
    assert!(!setup.folder.path().join("app/ran").exists());
}

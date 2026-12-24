//! Finds the project's own test command. Small models tend to say "done" without running anything,
//! so the code runs it after an edit.

use std::fs;
use std::path::Path;

use crate::process::find_program;
use crate::workspace::Workspace;

/// Outcome of running the project's tests.
#[derive(Clone, Debug, PartialEq)]
pub struct Verification {
    pub command: String,
    pub ok: bool,
    pub summary: String,
    pub output: String,
    pub seconds: f64,
}

pub fn detect_command(workspace: &Workspace) -> Option<String> {
    let root = workspace.root();
    let exists = |name: &str| root.join(name).is_file();
    let text = |name: &str| fs::read_to_string(root.join(name)).unwrap_or_default();
    let command = if exists("Cargo.toml") {
        "cargo test -q".to_string()
    } else if exists("go.mod") {
        "go test ./...".to_string()
    } else if has_test_script(&text("package.json")) {
        "npm test --silent".to_string()
    } else if exists("pytest.ini")
        || exists("conftest.py")
        || exists("tests/conftest.py")
        || text("pyproject.toml").contains("[tool.pytest")
        || text("setup.cfg").contains("[tool:pytest")
        || text("tox.ini").contains("[pytest")
    {
        "python -m pytest -q -x".to_string()
    } else if has_python_tests(&root.join("tests")) {
        "python -m unittest discover -s tests".to_string()
    } else {
        return None;
    };
    find_program(command.split(' ').next()?, root).map(|_| command)
}

fn has_test_script(package: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(package)
        .ok()
        .and_then(|p| p.pointer("/scripts/test")?.as_str().map(|script| !script.contains("no test specified")))
        .unwrap_or(false)
}

fn has_python_tests(folder: &Path) -> bool {
    fs::read_dir(folder).into_iter().flatten().flatten().any(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        name.starts_with("test") && name.ends_with(".py")
    })
}

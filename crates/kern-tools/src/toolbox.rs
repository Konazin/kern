//! Runs the tools the model asks for, after the checks and the person's approval.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use kern_llm::{Cancel, ToolCall};
use serde_json::Value;

use crate::external::{ExternalTool, valid_name};
use crate::process::{self, Limits, Output};
use crate::verify::{Verification, detect_command};
use crate::{Approval, Approver, Decision, Journal, UndoReport, Workspace, command, files, git, policy, schema};

const READERS: [&str; 4] = ["list_files", "search_files", "read_file", "git"];
const WRITERS: [&str; 4] = ["edit_file", "write_file", "run_command", "git_commit"];

/// Bytes of an answer from outside that reach the model.
const EXTERNAL_OUTPUT: usize = 6000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// Planning: the tools that change things do not exist for the model.
    Read,
    Full,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Done,
    /// The person or the rules said no.
    Denied,
    Failed,
}

/// What happened, for each interface to say in the person's language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Summary {
    /// The status says it all.
    Plain,
    Files(usize),
    Matches(usize),
    Lines(usize),
    NewFile,
    Unchanged,
    TimedOut,
    ExitCode(i32),
    Interrupted,
    /// Why it failed or was blocked, in English.
    Reason(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolResult {
    pub status: Status,
    /// What the model reads.
    pub text: String,
    pub summary: Summary,
    /// File this call changed, if any.
    pub changed: Option<String>,
}

impl ToolResult {
    fn done(text: String, summary: Summary) -> Self {
        Self { status: Status::Done, text, summary, changed: None }
    }

    fn denied(what: &str, reason: Option<String>) -> Self {
        let text = match reason {
            Some(reason) => format!(
                "The user did not approve this {what} and said: {reason}\nNothing was changed. Follow what they said."
            ),
            None => format!(
                "The user did not approve this {what}. Nothing was changed. Do not try it again; explain what you need."
            ),
        };
        Self { status: Status::Denied, text, summary: Summary::Plain, changed: None }
    }

    fn failed(reason: String) -> Self {
        let summary = reason.lines().next().unwrap_or_default().chars().take(100).collect::<String>();
        Self {
            status: Status::Failed,
            text: format!("Error: {reason}"),
            summary: Summary::Reason(summary),
            changed: None,
        }
    }
}

pub struct Toolbox {
    workspace: Workspace,
    access: Access,
    approver: Arc<dyn Approver>,
    journal: Journal,
    git: bool,
    command_limits: Limits,
    verify_command: Option<String>,
    external: Vec<Arc<dyn ExternalTool>>,
}

impl Toolbox {
    pub fn new(root: &Path, data: &Path, access: Access, approver: Arc<dyn Approver>) -> std::io::Result<Self> {
        let workspace = Workspace::new(root)?;
        Ok(Self {
            access,
            approver,
            journal: Journal::open(data, &workspace),
            git: git::is_repository(&workspace),
            command_limits: Limits { timeout: Duration::from_secs(120), output: 6000 },
            verify_command: detect_command(&workspace),
            workspace,
            external: Vec::new(),
        })
    }

    pub fn workspace(&self) -> &Workspace {
        &self.workspace
    }

    pub fn access(&self) -> Access {
        self.access
    }

    /// Turns planning on or off between requests.
    pub fn set_access(&mut self, access: Access) {
        self.access = access;
    }

    /// Puts back the files of the latest request.
    pub fn undo(&mut self) -> Result<Option<UndoReport>, String> {
        self.journal.undo(&self.workspace)
    }

    /// Overrides the detected test command; `None` turns the check off.
    pub fn set_verify_command(&mut self, command: Option<String>) {
        self.verify_command = command;
    }

    /// Plugs in a tool from outside. It can never take the name of one that already exists.
    pub fn add_external(&mut self, tool: Arc<dyn ExternalTool>) -> Result<(), String> {
        let name = tool.name();
        if !valid_name(name) {
            return Err(format!("'{name}' is not a valid tool name"));
        }
        if READERS.contains(&name) || WRITERS.contains(&name) || self.external(name).is_some() {
            return Err(format!("there is already a tool called '{name}'"));
        }
        self.external.push(tool);
        Ok(())
    }

    fn external(&self, name: &str) -> Option<&Arc<dyn ExternalTool>> {
        self.external.iter().find(|tool| tool.name() == name)
    }

    /// Kern's own tools. They are few and always sent whole.
    pub fn schemas(&self) -> Vec<Value> {
        let mut tools = schema::readers(self.git);
        if self.access == Access::Full {
            tools.extend(schema::writers(self.git));
        }
        tools
    }

    /// Tools from outside, in the order they were added, which keeps the server's prompt cache valid.
    pub fn external_schemas(&self) -> Vec<Value> {
        self.external
            .iter()
            .filter(|tool| self.access == Access::Full || tool.reads_only())
            .map(|tool| schema::tool(tool.name(), tool.description(), tool.parameters()))
            .collect()
    }

    /// Starts a new entry in the undo history.
    pub fn begin(&mut self, request: &str) {
        self.journal.begin(request);
    }

    pub fn run(&mut self, call: &ToolCall, cancel: &Cancel) -> ToolResult {
        let arguments = match &call.arguments {
            Ok(value) => value.clone(),
            Err(_) => {
                return ToolResult::failed(
                    "the arguments were not valid JSON, probably because the call was too long. Send a smaller edit"
                        .into(),
                );
            }
        };
        self.dispatch(&call.name, &Arguments(&arguments), cancel).unwrap_or_else(ToolResult::failed)
    }

    fn dispatch(&mut self, name: &str, args: &Arguments, cancel: &Cancel) -> Result<ToolResult, String> {
        if self.access == Access::Read && WRITERS.contains(&name) {
            return Ok(ToolResult::denied("change, because this session is read-only", None));
        }
        let workspace = &self.workspace;
        match name {
            "list_files" => {
                let text = files::list(workspace, args.text_or("path", "."), args.number("limit", 100)?.clamp(1, 300))?;
                Ok(count(text, "No files found.", Summary::Files))
            }
            "search_files" => {
                let limit = args.number("limit", 30)?.clamp(1, 100);
                let text = files::search(workspace, args.text("pattern")?, args.text_or("path", "."), limit)?;
                Ok(count(text, "No matches found.", Summary::Matches))
            }
            "read_file" => {
                let end = args.has("end_line").then(|| args.number("end_line", 1)).transpose()?;
                let text = files::read(workspace, args.text("path")?, args.number("start_line", 1)?.max(1), end)?;
                Ok(count(text, "", Summary::Lines))
            }
            "git" if self.git => {
                let limit = args.number("limit", 10)?.clamp(1, 50);
                let text =
                    git::read(workspace, args.text("action")?, args.text_or("path", "."), args.flag("staged"), limit)?;
                Ok(count(text, "No changes.", Summary::Lines))
            }
            "write_file" => {
                let path = args.text("path")?;
                let content = args.text("content")?.to_string();
                self.change(path, |_| Ok(content))
            }
            "edit_file" => {
                let (old, new) = (args.text("old_text")?.to_string(), args.text("new_text")?.to_string());
                self.change(args.text("path")?, |original| {
                    let original = original.ok_or("the file does not exist; use write_file to create it")?;
                    files::replace_once(original, &old, &new)
                })
            }
            "run_command" => self.command(args.text("command")?, cancel),
            "git_commit" if self.git => {
                let message = args.text("message")?.trim().to_string();
                let (paths, summary) = git::prepare(workspace, &message, &args.list("paths")?)?;
                let request = Approval::Commit { message: message.clone(), paths: paths.clone(), summary };
                if let Decision::No { reason } = self.approver.approve(&request) {
                    return Ok(ToolResult::denied("commit", reason));
                }
                Ok(ToolResult::done(git::commit(workspace, &message, &paths)?, Summary::Plain))
            }
            _ if self.external(name).is_some() => self.call_external(name, args.0, cancel),
            _ => {
                let known: Vec<_> = self
                    .schemas()
                    .iter()
                    .chain(&self.external_schemas())
                    .filter_map(|t| Some(t.pointer("/function/name")?.as_str()?.to_string()))
                    .collect();
                Err(format!("there is no tool called '{name}'. Available: {}", known.join(", ")))
            }
        }
    }

    fn call_external(&self, name: &str, arguments: &Value, cancel: &Cancel) -> Result<ToolResult, String> {
        let tool = self.external(name).ok_or("the tool is gone")?;
        if self.access == Access::Read && !tool.reads_only() {
            return Ok(ToolResult::denied("call, because this session is read-only", None));
        }
        let request = Approval::External {
            source: tool.source().into(),
            tool: name.into(),
            arguments: serde_json::to_string_pretty(arguments).unwrap_or_default(),
        };
        if let Decision::No { reason } = self.approver.approve(&request) {
            return Ok(ToolResult::denied("call", reason));
        }
        let text = tool.call(arguments, cancel).map_err(|error| process::shorten(&error, EXTERNAL_OUTPUT))?;
        Ok(ToolResult::done(process::shorten(&text, EXTERNAL_OUTPUT), Summary::Plain))
    }

    fn change(
        &mut self,
        path: &str,
        edit: impl FnOnce(Option<&str>) -> Result<String, String>,
    ) -> Result<ToolResult, String> {
        let file = self.workspace.writable(path)?;
        let name = self.workspace.relative(&file);
        let before = files::snapshot(&file)?;
        let original = before
            .as_deref()
            .map(|bytes| std::str::from_utf8(bytes).map_err(|_| format!("{name} is not a text file")))
            .transpose()?;
        let updated = edit(original)?;
        if original == Some(updated.as_str()) {
            return Ok(ToolResult::done(
                format!("{name} already has this content. Nothing changed."),
                Summary::Unchanged,
            ));
        }
        let diff = files::diff(&name, original.unwrap_or_default(), &updated);
        let new_file = before.is_none();
        if let Decision::No { reason } = self.approver.approve(&Approval::Write { path: name.clone(), diff, new_file })
        {
            return Ok(ToolResult::denied("edit", reason));
        }
        // The person may have taken a while to answer, so the approved diff must still be true.
        if self.workspace.writable(path)? != file || files::snapshot(&file)? != before {
            return Err(format!("{name} changed while waiting for approval. Read it again"));
        }
        self.journal
            .record(&name, before.as_deref(), updated.as_bytes())
            .map_err(|error| format!("the original could not be saved for undo, so nothing was written: {error}"))?;
        files::write_atomic(&file, Some(updated.as_bytes())).map_err(|error| error.to_string())?;
        let (text, summary) = if new_file {
            (format!("Created {name}."), Summary::NewFile)
        } else {
            (format!("Updated {name}."), Summary::Plain)
        };
        Ok(ToolResult { changed: Some(name), ..ToolResult::done(text, summary) })
    }

    fn command(&self, text: &str, cancel: &Cancel) -> Result<ToolResult, String> {
        let argv = command::parse(text)?;
        if let Some(reason) = policy::blocked(&argv, &self.workspace) {
            let text = format!("Blocked: {reason}. Nothing was run.");
            return Ok(ToolResult { status: Status::Denied, text, summary: Summary::Reason(reason), changed: None });
        }
        if let Decision::No { reason } = self.approver.approve(&Approval::Command { command: text.trim().to_string() })
        {
            return Ok(ToolResult::denied("command", reason));
        }
        let output = self.execute(argv, cancel)?;
        let summary = match output.code {
            _ if output.timed_out => Summary::TimedOut,
            Some(0) => Summary::Plain,
            Some(code) => Summary::ExitCode(code),
            None => Summary::Interrupted,
        };
        let text = format!("{}\n{}", self.describe(&output), output.text);
        Ok(ToolResult::done(text.trim_end().to_string(), summary))
    }

    fn execute(&self, mut argv: Vec<String>, cancel: &Cancel) -> Result<Output, String> {
        if policy::program_name(&argv) == "git" && policy::is_safe(&argv, &self.workspace) {
            // Reading may have been approved without a person, so the repository cannot choose programs to run.
            git::harden(&mut argv);
        }
        let env = [("PYTHONDONTWRITEBYTECODE", "1"), ("PYTHONIOENCODING", "utf-8")];
        process::run(&argv, self.workspace.root(), &env, &self.command_limits, cancel)
            .map_err(|error| error.to_string())
    }

    fn describe(&self, output: &Output) -> String {
        match output.code {
            _ if output.timed_out => format!("stopped after {}s", self.command_limits.timeout.as_secs()),
            Some(code) => format!("exit code {code}"),
            None => "stopped".into(),
        }
    }

    /// Runs the project's tests. `None` when there are none, they could not start, or were not approved.
    pub fn verify(&self, cancel: &Cancel) -> Option<Verification> {
        let command = self.verify_command.clone()?;
        let argv = command::parse(&command).ok()?;
        if policy::blocked(&argv, &self.workspace).is_some()
            || self.approver.approve(&Approval::Verify { command: command.clone() }) != Decision::Yes
        {
            return None;
        }
        let started = Instant::now();
        let output = self.execute(argv, cancel).ok()?;
        // unittest (5) and pytest (5) use this code when no test ran, which is not a failure of the edit.
        if output.code == Some(5) && command.starts_with("python") {
            return None;
        }
        Some(Verification {
            command,
            ok: output.success(),
            summary: self.describe(&output),
            output: output.text,
            seconds: started.elapsed().as_secs_f64(),
        })
    }

    pub fn has_verification(&self) -> bool {
        self.verify_command.is_some()
    }
}

fn count(text: String, empty: &str, unit: fn(usize) -> Summary) -> ToolResult {
    let total = if text == empty { 0 } else { text.lines().filter(|line| !line.starts_with('[')).count() };
    ToolResult::done(text, unit(total))
}

/// Reads arguments the way small models send them: numbers and lists may arrive as text.
struct Arguments<'a>(&'a Value);

impl Arguments<'_> {
    fn has(&self, key: &str) -> bool {
        self.0.get(key).is_some_and(|value| !value.is_null())
    }

    fn text(&self, key: &str) -> Result<&str, String> {
        match self.0.get(key) {
            Some(Value::String(text)) => Ok(text),
            Some(Value::Null) | None => Err(format!("the argument '{key}' is missing")),
            Some(_) => Err(format!("the argument '{key}' must be text")),
        }
    }

    fn text_or<'b>(&'b self, key: &str, default: &'b str) -> &'b str {
        self.text(key).ok().filter(|text| !text.is_empty()).unwrap_or(default)
    }

    fn number(&self, key: &str, default: usize) -> Result<usize, String> {
        let number = match self.0.get(key) {
            None | Some(Value::Null) => Some(default),
            Some(Value::String(text)) if text.trim().is_empty() => Some(default),
            Some(Value::String(text)) => text.trim().parse().ok(),
            Some(value) => value.as_f64().filter(|number| *number >= 0.0).map(|number| number as usize),
        };
        number.ok_or_else(|| format!("the argument '{key}' must be a whole number"))
    }

    fn flag(&self, key: &str) -> bool {
        match self.0.get(key) {
            Some(Value::Bool(value)) => *value,
            Some(Value::String(text)) => text.eq_ignore_ascii_case("true"),
            _ => false,
        }
    }

    fn list(&self, key: &str) -> Result<Vec<String>, String> {
        let parsed;
        let items = match self.0.get(key) {
            Some(Value::Array(items)) => items,
            Some(Value::String(text)) => match serde_json::from_str(text) {
                Ok(Value::Array(items)) => {
                    parsed = items;
                    &parsed
                }
                _ => return Ok(vec![text.clone()]),
            },
            _ => return Err(format!("the argument '{key}' must be a list")),
        };
        items
            .iter()
            .map(|v| v.as_str().map(String::from).ok_or_else(|| format!("'{key}' must be a list of texts")))
            .collect()
    }
}

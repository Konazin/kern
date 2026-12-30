//! Runs the tools the model asks for, after the checks and the person's approval.

use std::cell::RefCell;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use kern_llm::{Cancel, ToolCall};
use serde_json::Value;

use crate::extras::{self, Extras};
use crate::policy::Reach;
use crate::process::{self, Limits, Output, Place};
use crate::sandbox::{Sandbox, wanted_internet};
use crate::secrets;
use crate::verify::{Check, Verification, checks, checks_for, essential};
use crate::{
    Approval, Approver, Decision, Journal, Moment, UndoReport, Workspace, command, files, git, leftovers, policy,
    schema,
};

const USE_GIT_COMMIT: &str = "to commit, call the tool git_commit with message and paths; it also adds the files";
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
    /// Only the first lines of a file, because the model reached its limit.
    FirstPart(usize),
    /// The model reached its limit before the end of the call.
    CutOff,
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

    /// For a call that did not arrive whole. Without the reason, the model would send the same one again.
    fn cut_off(tool: &str, limit: u64) -> Self {
        let advice = match tool {
            "write_file" | "edit_file" => "Change the file with several small edit_file calls.",
            _ => "Send a shorter call.",
        };
        let text = format!(
            "Error: your reply reached {} and was cut before this call ended, so nothing was \
             done. Do not send the same call again. {advice}",
            limit_name(limit)
        );
        Self { status: Status::Failed, text, summary: Summary::CutOff, changed: None }
    }

    pub fn failed(reason: String) -> Self {
        let summary = reason.lines().next().unwrap_or_default().chars().take(100).collect::<String>();
        Self {
            status: Status::Failed,
            text: format!("Error: {reason}"),
            summary: Summary::Reason(summary),
            changed: None,
        }
    }
}

/// The server does not say the size when Kern stops a reply that only repeats itself.
fn limit_name(limit: u64) -> String {
    if limit > 0 { format!("the limit of {limit} tokens") } else { "the limit".into() }
}

/// What comes after what is already in a file that is being written in parts. The model may start over, or repeat the
/// lines that it was shown.
fn joined(before: &str, more: &str) -> String {
    let first = |text: &str| text.lines().find(|line| !line.trim().is_empty()).map(str::to_string);
    if before.lines().count() > 1 && first(before) == first(more) {
        return more.into();
    }
    let (old, new): (Vec<&str>, Vec<&str>) = (before.lines().collect(), more.lines().collect());
    let after = |lines: usize| more.split_inclusive('\n').skip(lines).collect::<String>();
    let repeated = (1..=old.len().min(new.len())).rev().find(|&size| old[old.len() - size..] == new[..size]);
    if let Some(lines) = repeated {
        return format!("{before}{}", after(lines));
    }
    // It may also write again something that is already there, in other words.
    let names = |lines: &[&str]| -> Vec<(usize, String)> {
        lines.iter().enumerate().filter_map(|(at, line)| Some((at, declared(line)?))).collect()
    };
    let outer = |line: &str| !line.starts_with(char::is_whitespace);
    let again = names(&new).into_iter().find(|(at, _)| outer(new[*at]));
    let Some((start, name)) = again else { return format!("{before}{more}") };
    let Some(at) = old.iter().position(|line| outer(line) && declared(line).as_ref() == Some(&name)) else {
        return format!("{before}{more}");
    };
    let (inside, more_inside) = (names(&old[at + 1..]), names(&new[start + 1..]));
    if !inside.is_empty() && !more_inside.iter().any(|(_, name)| inside.iter().any(|(_, old)| old == name)) {
        return format!("{before}{}", after(start + 1)); // the same class, with only the methods that were missing
    }
    let first_one = !old[..at].iter().any(|line| declared(line).is_some());
    if first_one && start > 0 {
        return more.into();
    }
    before.split_inclusive('\n').take(at).chain([more]).collect()
}

/// What a line of code declares, such as `class Stock`.
fn declared(line: &str) -> Option<String> {
    const KINDS: [&str; 9] = ["class", "def", "fn", "struct", "enum", "trait", "interface", "function", "func"];
    let words: Vec<&str> = line.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty()).collect();
    let at = words.iter().take(4).position(|word| KINDS.contains(word))?;
    Some(format!("{} {}", words[at], words.get(at + 1)?))
}

const NO_INTERNET: &str = "[this command has no internet access, and the user did not allow it]";

pub struct Toolbox {
    workspace: Workspace,
    access: Access,
    approver: Arc<dyn Approver>,
    journal: Journal,
    git: bool,
    command_limits: Limits,
    /// Runs the project's tests, or compiles it, after an edit.
    checks_edits: bool,
    /// Checking may take longer than what the model runs: it compiles everything the first time.
    check_limits: Limits,
    extras: Extras,
    sandbox: Option<Sandbox>,
    /// Commands in the sandbox have internet from the start.
    internet: Arc<AtomicBool>,
    /// The latest run of each check, while nothing changed after it.
    fresh: RefCell<Vec<Verification>>,
    /// The person approved the tests during this request, so they are not asked about after each edit.
    tests_approved: RefCell<Vec<String>>,
    /// A new file that only has its first part, because the reply with it was cut.
    unfinished: Option<String>,
    /// The steps of this request as the model wrote them, when it has the tool for that.
    tasks: Option<Vec<Task>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Task {
    pub text: String,
    pub done: bool,
}

impl Task {
    fn read(line: &str) -> Self {
        let line = line.trim().trim_start_matches(['-', '*', ' ']);
        let marked = ["[x]", "[X]", "✓"].iter().find_map(|mark| line.strip_prefix(mark));
        let open = ["[ ]", "[]"].iter().find_map(|mark| line.strip_prefix(mark));
        Self { done: marked.is_some(), text: marked.or(open).unwrap_or(line).trim().into() }
    }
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
            checks_edits: true,
            check_limits: Limits { timeout: Duration::from_secs(300), output: 6000 },
            workspace,
            extras: Extras::default(),
            sandbox: None,
            internet: Arc::default(),
            fresh: RefCell::default(),
            tests_approved: RefCell::default(),
            unfinished: None,
            tasks: None,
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
        self.forget_tests();
        self.journal.undo(&self.workspace)
    }

    /// Puts back what a conversation changed from a moment on.
    pub fn undo_since(&mut self, since: Moment) -> Result<Option<UndoReport>, String> {
        self.forget_tests();
        self.journal.undo_since(&self.workspace, since)
    }

    /// Says which conversation the next request belongs to.
    pub fn set_moment(&mut self, moment: Moment) {
        self.journal.set_moment(moment);
    }

    /// From now on nobody runs the tests after an edit, unless the model does it.
    pub fn stop_checking(&mut self) {
        self.checks_edits = false;
    }

    /// Holds approved commands inside the project from now on.
    pub fn set_sandbox(&mut self, sandbox: Option<Sandbox>) {
        self.sandbox = sandbox;
    }

    /// How long a command may take, and how long the tests and builds of the project may.
    pub fn set_timeouts(&mut self, commands: Option<Duration>, checks: Option<Duration>) {
        self.command_limits.timeout = commands.unwrap_or(self.command_limits.timeout);
        self.check_limits.timeout = checks.unwrap_or(self.check_limits.timeout);
    }

    /// Shares the switch that gives internet to commands without asking each time.
    pub fn set_internet(&mut self, internet: Arc<AtomicBool>) {
        self.internet = internet;
    }

    /// Gives the model a tool to write down the steps of a request.
    pub fn set_task_list(&mut self, on: bool) {
        self.tasks = on.then(Vec::new);
    }

    pub fn tasks(&self) -> &[Task] {
        self.tasks.as_deref().unwrap_or_default()
    }

    /// Plugs in skills and tools from outside, in place of those from before.
    pub fn set_extras(&mut self, extras: Extras) {
        self.extras = extras;
    }

    pub fn extras(&mut self) -> &mut Extras {
        &mut self.extras
    }

    /// Kern's own tools. They are few and always sent whole.
    pub fn schemas(&self) -> Vec<Value> {
        let mut tools = schema::readers(self.git);
        if self.access == Access::Full {
            tools.extend(schema::writers(self.git));
            tools.extend(self.tasks.is_some().then(schema::tasks));
        }
        tools
    }

    /// The tools that reach skills and tools from outside, if there are any. `room` is in letters.
    pub fn extra_schemas(&self, room: usize) -> Vec<Value> {
        self.extras.schemas(self.access == Access::Read, room)
    }

    /// Starts a new entry in the undo history.
    pub fn begin(&mut self, request: &str) {
        self.forget_tests();
        self.tests_approved.borrow_mut().clear();
        self.unfinished = None;
        self.tasks.iter_mut().for_each(Vec::clear);
        self.journal.begin(request);
    }

    pub fn run(&mut self, call: &ToolCall, cancel: &Cancel) -> ToolResult {
        let arguments = match &call.arguments {
            Ok(value) => value.clone(),
            Err(_) => {
                return ToolResult::failed(
                    "the arguments were not valid JSON. Send the call again, with quotes and line breaks escaped"
                        .into(),
                );
            }
        };
        self.dispatch(&call.name, &Arguments(&arguments), cancel).unwrap_or_else(ToolResult::failed)
    }

    /// Does what can be done with a call that was cut by the limit of a reply. Without a graphics card its text took
    /// minutes, so the part of a new file that arrived is kept, and the model goes on from there.
    pub fn run_cut(&mut self, call: &ToolCall, limit: u64) -> ToolResult {
        let part = || {
            // Some models write the path last, but only one file can be going on.
            let path = call.text("path").or_else(|| self.unfinished.clone())?;
            let (content, _) = call.partial("content")?;
            let content = content[..content.rfind('\n')? + 1].to_string();
            let file = self.workspace.writable(&path).ok()?;
            let new = !file.exists() || self.unfinished.as_ref() == Some(&self.workspace.relative(&file));
            (new && !content.trim().is_empty()).then_some((path, content))
        };
        let part = if call.name == "write_file" && self.access == Access::Full { part() } else { None };
        let Some((path, content)) = part else { return ToolResult::cut_off(&call.name, limit) };
        let result = self.write(&path, &content).unwrap_or_else(ToolResult::failed);
        let Some(name) = result.changed.clone() else { return result };
        let file = self.workspace.root().join(&name);
        let written = std::fs::read_to_string(file).unwrap_or_default();
        let lines: Vec<&str> = written.lines().collect();
        let text = format!(
            "Your reply reached {} in the middle of this file, so {name} has only its first {} lines. They end with:\n\
             {}\n\nNow call write_file with the same path and only the lines that come after these. They will be added \
             to the end.",
            limit_name(limit),
            lines.len(),
            lines[lines.len().saturating_sub(4)..].join("\n")
        );
        self.unfinished = Some(name);
        ToolResult { text, summary: Summary::FirstPart(lines.len()), ..result }
    }

    /// The file that still misses its end.
    pub fn unfinished(&self) -> Option<&str> {
        self.unfinished.as_deref()
    }

    fn write(&mut self, path: &str, content: &str) -> Result<ToolResult, String> {
        let going_on = self.unfinished.is_some()
            && self.unfinished == self.workspace.writable(path).ok().map(|file| self.workspace.relative(&file));
        let result = self.change(path, |before| match before.filter(|_| going_on) {
            Some(before) => Ok(joined(before, content)),
            None => Ok(content.into()),
        })?;
        if going_on && result.status == Status::Done {
            self.unfinished = None;
        }
        Ok(result)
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
            // Without the name of the right tool, a small model tries the same call until it gives up.
            "git" if self.git && ["commit", "add"].contains(&args.text("action")?) => Err(match self.access {
                Access::Read => "this session is read-only, so there is nothing to commit".into(),
                _ => USE_GIT_COMMIT.into(),
            }),
            "git" if self.git => {
                let limit = args.number("limit", 10)?.clamp(1, 50);
                let text =
                    git::read(workspace, args.text("action")?, args.text_or("path", "."), args.flag("staged"), limit)?;
                Ok(count(text, "No changes.", Summary::Lines))
            }
            "write_file" => {
                let path = args.text("path")?;
                let content = args.text("content")?.to_string();
                self.write(path, &content)
            }
            "edit_file" => {
                let (old, new) = (args.text("old_text")?.to_string(), args.text("new_text")?.to_string());
                let result = self.change(args.text("path")?, |original| {
                    let original = original.ok_or("the file does not exist; use write_file to create it")?;
                    files::replace_once(original, &old, &new)
                })?;
                if result.changed.is_some() && result.changed == self.unfinished {
                    self.unfinished = None; // it is going on in its own way
                }
                Ok(result)
            }
            "update_tasks" if self.tasks.is_some() => {
                let tasks: Vec<Task> =
                    args.list("tasks")?.iter().flat_map(|text| text.lines()).map(Task::read).collect();
                let done = tasks.iter().filter(|task| task.done).count();
                let next = tasks.iter().find(|task| !task.done);
                let next = next.map_or("Everything is done.".into(), |task| format!("Next: {}", task.text));
                let text = format!("{done} of {} done. {next}", tasks.len());
                self.tasks = Some(tasks);
                Ok(ToolResult::done(text.clone(), Summary::Reason(text)))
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
            extras::LOAD => {
                let text = self.extras.load(args.text("name")?, self.access == Access::Read)?;
                Ok(ToolResult::done(text, Summary::Plain))
            }
            extras::USE => self.use_extra(args.text("name")?, &args.inner("arguments")?, cancel),
            // Models also call them straight by their names.
            _ if self.extras.find(name, false).is_some() => self.use_extra(name, args.0, cancel),
            _ => {
                let known: Vec<_> = self
                    .schemas()
                    .iter()
                    .chain(&self.extra_schemas(0))
                    .filter_map(|t| Some(t.pointer("/function/name")?.as_str()?.to_string()))
                    .collect();
                Err(format!("there is no tool called '{name}'. Available: {}", known.join(", ")))
            }
        }
    }

    fn use_extra(&self, name: &str, arguments: &Value, cancel: &Cancel) -> Result<ToolResult, String> {
        let Some(tool) = self.extras.find(name, false) else {
            // Says what there is, or how to use a skill.
            return Err(self.extras.load(name, self.access == Access::Read).map_or_else(
                |error| error,
                |_| format!("'{name}' is not a tool. Read it with {} and follow it", extras::LOAD),
            ));
        };
        if self.access == Access::Read && !tool.reads_only() {
            return Ok(ToolResult::denied("call, because this session is read-only", None));
        }
        if let Some(missing) = extras::missing(name, tool.as_ref(), arguments) {
            return Err(missing);
        }
        let request = Approval::External {
            source: tool.source().into(),
            tool: tool.name().into(),
            arguments: serde_json::to_string_pretty(arguments).unwrap_or_default(),
        };
        if let Decision::No { reason } = self.approver.approve(&request) {
            return Ok(ToolResult::denied("call", reason));
        }
        self.forget_tests();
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
        // A new one is fine: whoever writes it knows what is in it.
        if files::keeps_secrets(&file) && file.exists() {
            return Err(secrets::refusal(path));
        }
        let before = files::snapshot(&file)?;
        let original = before
            .as_deref()
            .map(|bytes| std::str::from_utf8(bytes).map_err(|_| format!("{name} is not a text file")))
            .transpose()?;
        let mut updated = edit(original)?;
        if original == Some(updated.as_str()) {
            return Ok(ToolResult::done(
                format!("{name} already has this content. Nothing changed."),
                Summary::Unchanged,
            ));
        }
        let diff = files::diff(&name, original.unwrap_or_default(), &updated);
        let new_file = before.is_none();
        let request = Approval::Write { path: name.clone(), diff: diff.clone(), new_file };
        let mut refusal = None;
        match self.approver.approve(&request) {
            Decision::Yes => {}
            Decision::No { reason } => return Ok(ToolResult::denied("edit", reason)),
            Decision::Part { refused } => {
                updated = files::without(original.unwrap_or_default(), &updated, &refused);
                let (_, left) = files::split_diff(&diff, &refused);
                refusal = Some(format!(
                    "The user refused these parts, which stay as they were. Do not try them again:\n{}",
                    left.trim_end()
                ));
            }
        }
        // The person may have taken a while to answer, so the approved diff must still be true.
        if self.workspace.writable(path)? != file || files::snapshot(&file)? != before {
            return Err(format!("{name} changed while waiting for approval. Read it again"));
        }
        self.forget_tests();
        self.journal
            .record(&name, before.as_deref(), updated.as_bytes())
            .map_err(|error| format!("the original could not be saved for undo, so nothing was written: {error}"))?;
        files::write_atomic(&file, Some(updated.as_bytes())).map_err(|error| error.to_string())?;
        let (text, summary) = if new_file {
            (format!("Created {name}."), Summary::NewFile)
        } else {
            (format!("Updated {name}."), Summary::Plain)
        };
        let leftovers = leftovers::after_edit(&self.workspace, &file, original.unwrap_or_default(), &updated);
        let text = [Some(text), refusal, leftovers].into_iter().flatten().collect::<Vec<_>>().join("\n\n");
        Ok(ToolResult { changed: Some(name), ..ToolResult::done(text, summary) })
    }

    fn command(&self, text: &str, cancel: &Cancel) -> Result<ToolResult, String> {
        let text = command::without_python_path(command::without_cd(text, &self.workspace)?);
        let text = &command::with_real_paths(text, &self.workspace);
        let staging = self.git && text.starts_with("git add ");
        if self.git && (text.starts_with("git commit ") || staging && text.contains("git commit ")) {
            // The tool shows the person what goes in. Rewriting an old commit is another matter.
            if !text.contains("--amend") && !text.contains("--fixup") {
                return Err(USE_GIT_COMMIT.into());
            }
        }
        let argv = command::parse(text)?;
        if let Some(reason) = policy::blocked(&argv, &self.workspace) {
            let text = format!("Blocked: {reason}. Nothing was run.");
            return Ok(ToolResult { status: Status::Denied, text, summary: Summary::Reason(reason), changed: None });
        }
        // The same command that Kern would run after the edit needs the same permission.
        let check = self.check(&argv);
        let command = text.trim().to_string();
        let request = match &check {
            Some(check) => Approval::Verify { command, builds: check.builds, held: self.sandbox.is_some() },
            None => Approval::Command { command },
        };
        if let Decision::No { reason } = self.approver.approve(&request) {
            let mut denied = ToolResult::denied("command", reason);
            if staging {
                denied.text += &format!("\nIf the task is a commit: {USE_GIT_COMMIT}");
            }
            return Ok(denied);
        }
        let started = Instant::now();
        if let Some(check) = &check {
            self.tests_approved.borrow_mut().push(check.command.clone());
        }
        // Only what is known to change nothing leaves the latest result of the tests valid.
        if !policy::is_safe(&argv, &self.workspace) {
            self.forget_tests();
        }
        let limits = if check.is_some() { &self.check_limits } else { &self.command_limits };
        let output = self.execute(text, argv, limits, cancel)?;
        if let Some(check) = check.filter(|_| output.code.is_some()) {
            self.fresh.borrow_mut().extend(self.verification(&check, &output, started));
        }
        let summary = match output.code {
            _ if output.timed_out => Summary::TimedOut,
            Some(0) => Summary::Plain,
            Some(code) => Summary::ExitCode(code),
            None => Summary::Interrupted,
        };
        let text = format!("{}\n{}", Self::describe(&output, limits), output.text);
        Ok(ToolResult::done(text.trim_end().to_string(), summary))
    }

    fn execute(
        &self,
        command: &str,
        mut argv: Vec<String>,
        limits: &Limits,
        cancel: &Cancel,
    ) -> Result<Output, String> {
        if policy::program_name(&argv) == "git" && policy::is_safe(&argv, &self.workspace) {
            // Reading may have been approved without a person, so the repository cannot choose programs to run.
            git::harden(&mut argv);
        }
        if policy::program_name(&argv) == "grep" && policy::is_safe(&argv, &self.workspace) {
            secrets::keep_out(&mut argv);
        }
        let reach = match policy::reach(&argv) {
            Reach::Project if self.internet.load(Ordering::Relaxed) => Reach::Internet,
            reach => reach,
        };
        let output = self.start(&argv, reach, limits, cancel)?;
        if self.sandbox.is_none() || reach != Reach::Project || output.success() || !wanted_internet(&output.text) {
            return Ok(output);
        }
        let request = Approval::Internet { command: command.trim().to_string() };
        if self.approver.approve(&request) == Decision::Yes {
            return self.start(&argv, Reach::Internet, limits, cancel);
        }
        let text = output.text + "\n" + NO_INTERNET;
        Ok(Output { text, ..output })
    }

    fn start(&self, argv: &[String], reach: Reach, limits: &Limits, cancel: &Cancel) -> Result<Output, String> {
        let env = [("PYTHONDONTWRITEBYTECODE", "1"), ("PYTHONIOENCODING", "utf-8")];
        let place = match &self.sandbox {
            Some(sandbox) if reach != Reach::Computer => {
                Place::Inside { sandbox, folders: &self.extras.folders(), internet: reach == Reach::Internet }
            }
            _ => Place::Free,
        };
        let mut output = process::run(argv, self.workspace.root(), &place, &env, limits, cancel)
            .map_err(|error| error.to_string())?;
        if matches!(place, Place::Inside { .. }) && !output.success() && output.text.contains("Read-only file system") {
            output.text += "\n[commands can only write inside the project and /tmp]";
        }
        Ok(output)
    }

    fn describe(output: &Output, limits: &Limits) -> String {
        match output.code {
            _ if output.timed_out => format!("stopped after {}s", limits.timeout.as_secs()),
            Some(code) => format!("exit code {code}"),
            None => "stopped".into(),
        }
    }

    /// The check that this command is, however its options are ordered. `python` and `python3` are the same here.
    fn check(&self, argv: &[String]) -> Option<Check> {
        let same = |argv: &[String]| -> Vec<String> {
            let mut argv: Vec<String> =
                argv.iter().filter(|arg| !["-v", "-q"].contains(&arg.as_str())).cloned().collect();
            if let Some(program) = argv.first_mut().filter(|program| *program == "python3") {
                program.truncate("python".len());
            }
            argv.sort();
            argv
        };
        let all = if self.checks_edits { checks(&self.workspace) } else { Vec::new() };
        all.into_iter().find(|check| command::parse(&check.command).is_ok_and(|test| same(&test) == same(argv)))
    }

    fn verification(&self, check: &Check, output: &Output, started: Instant) -> Option<Verification> {
        // unittest (5) and pytest (5) use this code when no test ran, which is not a failure of the edit.
        if output.code == Some(5) && check.command.starts_with("python") {
            return None;
        }
        // What was missing is the internet, or the time to compile, and not something in the code.
        if !output.success() && (output.text.ends_with(NO_INTERNET) || check.builds && output.timed_out) {
            return None;
        }
        Some(Verification {
            command: check.command.clone(),
            ok: output.success(),
            builds: check.builds,
            summary: Self::describe(output, &self.check_limits),
            output: essential(&output.text, self.workspace.root()),
            seconds: started.elapsed().as_secs_f64(),
        })
    }

    /// How to check these files, or everything when there are none to look at.
    pub fn checks(&self, files: Option<&[String]>) -> Vec<Check> {
        match files {
            _ if !self.checks_edits => Vec::new(),
            Some(files) => checks_for(&self.workspace, files),
            None => checks(&self.workspace),
        }
    }

    /// Runs the project's tests, or tells how they went when nothing changed since the model ran them. Stops at the
    /// first that fails. `None` when there are none, they could not start, or were not approved.
    pub fn verify(&self, checks: &[Check], cancel: &Cancel) -> Option<Verification> {
        let mut all: Option<Verification> = None;
        for check in checks {
            let Some(result) = self.verify_one(check, cancel) else { continue };
            if !result.ok {
                return Some(result);
            }
            all = Some(match all {
                None => result,
                Some(before) => Verification {
                    command: format!("{} + {}", before.command, result.command),
                    builds: before.builds && result.builds,
                    seconds: before.seconds + result.seconds,
                    ..result
                },
            });
        }
        all
    }

    fn verify_one(&self, check: &Check, cancel: &Cancel) -> Option<Verification> {
        let fresh = self.fresh.borrow().iter().rev().find(|run| run.command == check.command).cloned();
        if fresh.is_some() {
            return fresh;
        }
        let command = check.command.clone();
        let argv = command::parse(&command).ok()?;
        if policy::blocked(&argv, &self.workspace).is_some() || cancel.is_cancelled() {
            return None;
        }
        if !self.tests_approved.borrow().contains(&command) {
            let request =
                Approval::Verify { command: command.clone(), builds: check.builds, held: self.sandbox.is_some() };
            if self.approver.approve(&request) != Decision::Yes {
                return None;
            }
            self.tests_approved.borrow_mut().push(command.clone());
        }
        let started = Instant::now();
        let output = self.execute(&command, argv, &self.check_limits, cancel).ok()?;
        let result = self.verification(check, &output, started)?;
        self.fresh.borrow_mut().push(result.clone());
        Some(result)
    }

    /// Makes the next check run the tests again, whatever happened before.
    pub fn forget_tests(&self) {
        self.fresh.borrow_mut().clear();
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

    /// The arguments of another tool. Small models may write them as text, or without the object around them.
    fn inner(&self, key: &str) -> Result<Value, String> {
        match self.0.get(key) {
            Some(Value::Object(_)) => Ok(self.0[key].clone()),
            Some(Value::String(text)) if !text.trim().is_empty() => serde_json::from_str(text)
                .ok()
                .filter(Value::is_object)
                .ok_or_else(|| format!("the argument '{key}' must be an object")),
            _ => {
                let rest = self.0.as_object().into_iter().flatten().filter(|(name, _)| *name != "name" && *name != key);
                Ok(rest.map(|(name, value)| (name.clone(), value.clone())).collect::<serde_json::Map<_, _>>().into())
            }
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_next_part_goes_after_the_first_without_repeating_it() {
        let before = "import json\n\ndef a():\n    pass\n";
        assert_eq!(joined(before, "def b():\n"), format!("{before}def b():\n"));
        assert_eq!(joined(before, "def a():\n    pass\ndef b():\n"), format!("{before}def b():\n"));
        // It wrote everything again, from the start.
        let whole = "import json\n\ndef a():\n    pass\n\ndef b():\n    pass\n";
        assert_eq!(joined(before, whole), whole);
    }

    #[test]
    fn a_part_that_starts_over_in_other_words_leaves_no_second_copy() {
        let before = "import json\n\nclass Stock:\n    def add(self):\n        pass\n";
        let again = "from json import dumps\n\nclass Stock(object):\n    def add(self):\n        self.n += 1\n";
        assert_eq!(joined(before, again), again);
        let without_imports = "class Stock(object):\n    def add(self):\n        self.n += 1\n";
        assert_eq!(joined(before, without_imports), format!("import json\n\n{without_imports}"));
        // The class is only there to say where the next methods go.
        let methods = "class Stock:\n    def total(self):\n        return 0\n";
        assert_eq!(joined(before, methods), format!("{before}    def total(self):\n        return 0\n"));
        let two = "def a():\n    pass\n\ndef b():\n    x = 1\n";
        let second = "def b():\n    x = 2\n    return x\n";
        assert_eq!(joined(two, second), format!("def a():\n    pass\n\n{second}"));
    }
}

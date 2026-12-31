//! `kern run`: one task without the interface, for scripts and benchmarks. The answer goes to stdout and
//! the progress to stderr, so the output can be piped.

use std::fs;
use std::io::{self, IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use clap::{Args, ValueEnum};
use kern_core::{Agent, Answer, Error, Event, Report, Stop};
use kern_llm::{Backend, Cancel, HttpBackend, LocalServer};
use kern_tools::{Access, Approval, Moment, Status, Summary, Toolbox, Workspace};
use serde_json::{Value, json};

use crate::approve::{self, Commands, Rules};
use crate::config::{self, Config};
use crate::explain::{describe, explain, explain_model};
use crate::extras::Catalog;
use crate::language::{ENGLISH, t};
use crate::models::Models;
use crate::saved;
use crate::sessions::{Session, Store, now};
use crate::trace::{Trace, TraceBackend};

/// The work was done, but the project's tests fail.
const UNVERIFIED: u8 = 2;
const CANCELLED: u8 = 130;

/// Independent prompt and tool-description treatments, with A as the unchanged control.
#[derive(Clone, Copy, Debug, Default, ValueEnum)]
enum PromptProfile {
    #[default]
    A,
    B,
    C,
    D,
}

impl PromptProfile {
    fn prompt_v2(self) -> bool {
        matches!(self, Self::B | Self::D)
    }

    fn guidance_v2(self) -> bool {
        matches!(self, Self::C | Self::D)
    }
}

#[derive(Args)]
pub struct Options {
    /// What to do; without it, reads standard input
    #[arg(short, long = "message", value_name = "TASK")]
    message: Option<String>,
    /// Goes on with the project's latest conversation, or starts one, and saves it
    #[arg(short = 'c', long = "continue")]
    going_on: bool,
    /// Allows creating and editing the project's files
    #[arg(long)]
    write: bool,
    /// Limits edits to this file (can be repeated)
    #[arg(long, value_name = "FILE", requires = "write")]
    only: Vec<String>,
    /// Commands approved without asking; `auto` means those that only read the project or run its tests.
    /// With --write and the sandbox, also code of the project and `python -c`
    #[arg(long, value_enum, default_value_t, value_name = "WHICH")]
    commands: Commands,
    /// Approves exactly this command (can be repeated)
    #[arg(long, value_name = "COMMAND")]
    allow_command: Vec<String>,
    /// Allows this tool of an MCP server, with any arguments (can be repeated)
    #[arg(long, value_name = "NAME")]
    allow_tool: Vec<String>,
    /// Allows committing
    #[arg(long, requires = "write")]
    allow_commit: bool,
    /// Does not run the project's tests after editing
    #[arg(long)]
    no_verify: bool,
    /// Uses another system prompt
    #[arg(long, value_name = "FILE")]
    prompt: Option<PathBuf>,
    /// Experimental A/B/C/D prompt profile (default: A, unchanged)
    #[arg(long, value_enum, conflicts_with = "prompt")]
    prompt_profile: Option<PromptProfile>,
    /// New local JSONL trace file; contains prompts, file contents and model output
    #[arg(long, value_name = "FILE")]
    trace: Option<PathBuf>,
    /// Prints a JSON object with the answer and the numbers
    #[arg(long)]
    json: bool,
    /// Hides the progress
    #[arg(short, long)]
    quiet: bool,
}

pub fn run(project: &Path, config: &Config, options: &Options) -> Result<ExitCode, String> {
    let task = task(options)?;
    let workspace = Workspace::new(project).map_err(|error| format!("{}: {error}", project.display()))?;
    let task = match task.as_str() {
        "/init" => (t().init)(kern_core::instruction_file(workspace.root())),
        _ => saved::expand(workspace.root(), task),
    };
    let data = config::data_folder()?;
    fs::create_dir_all(&data).map_err(|error| format!("{}: {error}", data.display()))?;

    let profile = options.prompt_profile.unwrap_or_default();
    let trace = options.trace.as_deref().map(Trace::open).transpose().map_err(|error| error.to_string())?;
    let mut settings = config.agent(&data);
    if let Some(path) = &options.prompt {
        settings.prompt = fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    }

    let store = options.going_on.then(|| Store::open(&data, &workspace));
    let sandbox = config.sandbox(&data)?;
    let internet = config.internet(&data);
    let rules = Arc::new(Rules {
        workspace,
        write: options.write,
        only: options.only.clone(),
        commands: options.commands,
        allowed: options.allow_command.clone(),
        tools: options.allow_tool.clone(),
        commit: options.allow_commit,
        held: sandbox.is_some() && !internet.load(Ordering::Relaxed),
        denied: Mutex::default(),
    });
    let access = if options.write { Access::Full } else { Access::Read };
    let mut tools = Toolbox::new(project, &data, access, rules.clone()).map_err(|error| error.to_string())?;
    if profile.guidance_v2() {
        tools.use_guidance_v2();
    }
    tools.set_extras(Catalog::new(config, &data, Vec::new()).open(tools.workspace().root()));
    tools.set_sandbox(sandbox);
    tools.set_internet(internet);
    let [commands, checks] = config.timeouts();
    tools.set_timeouts(commands, checks);
    if options.no_verify {
        tools.stop_checking();
    }

    let cancel = Cancel::default();
    let stop = cancel.clone();
    ctrlc::set_handler(move || {
        if stop.is_cancelled() {
            std::process::exit(CANCELLED.into()); // a second Ctrl+C does not wait for anything
        }
        stop.cancel();
    })
    .map_err(|error| error.to_string())?;

    let models = Models::new(config, &data);
    // Kept until the end: dropping it stops the model.
    let server = match models.options() {
        Some(server) => {
            if !options.quiet {
                eprintln!("{}", t().opening_model);
            }
            Some(LocalServer::start(&server, &cancel).map_err(|error| explain_model(&error))?)
        }
        None => None,
    };
    let backend = match &server {
        Some(server) => HttpBackend::new(server.url()),
        None => HttpBackend::at(models.endpoint()),
    };

    let backend: Arc<dyn Backend> = match &trace {
        Some(log) => Arc::new(TraceBackend::new(backend, log.clone())),
        None => Arc::new(backend),
    };
    let mut agent = Agent::new(backend, tools, settings);
    if profile.prompt_v2() {
        agent.use_prompt_v2();
    }
    if let Some(log) = &trace {
        let name = if options.prompt.is_some() { "custom".into() } else { format!("{profile:?}") };
        log.record(json!({"kind": "run_start", "profile": name}));
    }
    let asked = now();
    let mut session =
        store.as_ref().map(|store| store.list().into_iter().next().unwrap_or_else(|| Session::new(&task)));
    if let Some(session) = &session {
        agent.set_history(session.turns.clone());
        // So that undoing in the interface also knows what is done here.
        agent.tools().set_moment(Moment { conversation: session.id, time: asked });
    }
    let started = Instant::now();
    let result = agent.ask(&task, &cancel, &mut |event| {
        if let Some(log) = &trace {
            log.event(&event);
        }
        if !options.quiet {
            show(&event);
        }
    });
    let seconds = started.elapsed().as_secs_f64();

    if let Some((store, session)) = store.as_ref().zip(session.as_mut()).filter(|_| result.is_ok()) {
        // Old conversations do not have the time of each question.
        session.asked.resize(agent.history().len().saturating_sub(1), 0);
        session.asked.push(asked);
        session.turns = agent.history().to_vec();
        session.updated = now();
        store.save(session).map_err(|error| (t().not_saved)(&error.to_string()))?;
    }
    let report = agent.report();
    let denied = rules.denied.lock().unwrap().clone();
    if let Some(log) = &trace {
        log.record(json!({"kind": "run_end", "result": as_json(&result, report, &denied, seconds)}));
    }
    if options.json {
        println!("{}", as_json(&result, report, &denied, seconds));
    } else {
        print_answer(&result, report, &denied);
    }
    Ok(match result {
        Err(Error::Cancelled) => ExitCode::from(CANCELLED),
        Err(_) => ExitCode::FAILURE,
        Ok(_) if report.verification.as_ref().is_some_and(|v| !v.ok) => ExitCode::from(UNVERIFIED),
        Ok(_) => ExitCode::SUCCESS,
    })
}

fn task(options: &Options) -> Result<String, String> {
    let text = match &options.message {
        Some(message) => message.clone(),
        None if io::stdin().is_terminal() => return Err(t().say_the_task.into()),
        None => {
            let mut text = String::new();
            io::stdin().read_to_string(&mut text).map_err(|error| error.to_string())?;
            text
        }
    };
    let text = text.trim();
    if text.is_empty() { Err(t().empty_task.into()) } else { Ok(text.into()) }
}

fn show(event: &Event) {
    let texts = t();
    let result = |status: &str, summary: &Summary| match (status, describe(summary)) {
        ("", summary) if summary.is_empty() => {}
        ("", summary) => eprintln!("  {summary}"),
        (status, summary) if summary.is_empty() => eprintln!("  {status}"),
        (status, summary) => eprintln!("  {status}: {summary}"),
    };
    match event {
        Event::ToolStarted { name, target } => eprintln!("● {name} {target}"),
        Event::ToolFinished { status: Status::Done, summary, .. } => result("", summary),
        Event::ToolFinished { status: Status::Denied, summary, .. } => result(texts.not_allowed, summary),
        Event::ToolFinished { status: Status::Failed, summary, .. } => result(texts.did_not_work, summary),
        Event::VerifyStarted { builds } => {
            eprintln!("● {}", if *builds { texts.compiling } else { texts.project_tests });
        }
        Event::VerifyFinished(result) => {
            eprintln!("  {} ({:.1}s)", crate::tui::app::how_it_went(result), result.seconds);
        }
        Event::VerifySkipped => eprintln!("  {}", texts.did_not_run),
        Event::Compacted { before, after } => eprintln!("{}", (texts.context_shortened)(*before, *after)),
        Event::ExtraFailed { name, error } => eprintln!("{}", (texts.extra_failed)(name, error)),
        Event::Thinking { .. }
        | Event::Read(_)
        | Event::Text(_)
        | Event::Thought(_)
        | Event::Drafting { .. }
        | Event::TextReplaced(_) => {}
    }
}

fn print_answer(result: &Result<Answer, Error>, report: &Report, denied: &[Approval]) {
    let texts = t();
    let warn = |text: &str| eprintln!("{}: {text}", texts.warning);
    match result {
        Ok(answer) => {
            if !answer.text.is_empty() {
                println!("{}", answer.text);
            }
            match answer.stop {
                Stop::Finished => {}
                Stop::RoundLimit => warn(texts.round_limit),
                Stop::Repeating => warn(texts.repeating),
                Stop::Refused => warn(texts.refused_a_lot),
                Stop::NothingDone => warn(texts.nothing_done),
                Stop::NotTested => warn(texts.not_tested),
                Stop::CutOff => warn(texts.cut_off),
            }
        }
        Err(error) => eprintln!("{}: {}", texts.error, explain(error)),
    }
    if let Some(failed) = report.verification.as_ref().filter(|v| !v.ok) {
        warn(&format!(
            "{} ({})",
            if failed.builds { texts.does_not_compile } else { texts.tests_still_fail },
            failed.command
        ));
    }
    if result.is_err() && !report.files_changed.is_empty() {
        eprintln!("{}", (texts.already_changed)(&report.files_changed.join(", ")));
    }
    if !denied.is_empty() {
        let list: Vec<String> = denied.iter().map(|request| approve::describe(request, texts)).collect();
        eprintln!("{}", (texts.not_allowed_here)(&list.join("; ")));
    }
}

/// Same field names as `zc run --json`, so existing scripts keep working.
fn as_json(result: &Result<Answer, Error>, report: &Report, denied: &[Approval], seconds: f64) -> Value {
    let stats = &report.stats;
    let (outcome, error) = match result {
        Ok(_) => ("ok", String::new()),
        Err(Error::Cancelled) => ("cancelled", "cancelled".into()),
        Err(error) => ("error", error.to_string()),
    };
    let stop = result.as_ref().ok().map(|answer| match answer.stop {
        Stop::Finished => "finished",
        Stop::RoundLimit => "round_limit",
        Stop::Repeating => "repeating",
        Stop::Refused => "refused",
        Stop::NothingDone => "nothing_done",
        Stop::NotTested => "not_tested",
        Stop::CutOff => "cut_off",
    });
    // Scripts read this, so it does not change with the person's language.
    let denied: Vec<String> = denied.iter().map(|request| approve::describe(request, &ENGLISH)).collect();
    json!({
        "answer": result.as_ref().map_or("", |answer| &answer.text),
        "outcome": outcome,
        "stop": stop,
        "error": error,
        "files_changed": report.files_changed,
        "verified": report.verification.as_ref().map(|v| v.ok),
        "denied": denied,
        "duration_s": (seconds * 100.0).round() / 100.0,
        "stats": {
            "llm_calls": stats.llm_calls,
            "tool_calls": stats.tool_calls,
            "tool_rounds": stats.tool_rounds,
            "tool_errors": stats.tool_errors,
            "tool_denied": stats.tool_denied,
            "prompt_tokens": stats.prompt_tokens,
            "completion_tokens": stats.completion_tokens,
            "verify_runs": stats.verify_runs,
            "verify_failures": stats.verify_failures,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_four_profiles_are_independent() {
        for (profile, prompt, guidance) in [
            (PromptProfile::A, false, false),
            (PromptProfile::B, true, false),
            (PromptProfile::C, false, true),
            (PromptProfile::D, true, true),
        ] {
            assert_eq!(profile.prompt_v2(), prompt);
            assert_eq!(profile.guidance_v2(), guidance);
        }
    }
}

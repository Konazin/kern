use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use kern_cli::config::{self, Config};
use kern_cli::extras::Catalog;
use kern_cli::language::{Language, t};
use kern_cli::models::{self, Models};
use kern_cli::{demo, run, tui, update};
use kern_llm::{Backend, HttpBackend};
use kern_tools::{Extra, Journal, Workspace};

/// Coding agent for local models. Without a command, opens the interface
#[derive(Parser)]
#[command(name = "kern", version)]
struct Cli {
    /// Project folder
    #[arg(short = 'C', long, alias = "projeto", global = true, default_value = ".", value_name = "FOLDER")]
    project: PathBuf,
    /// Address of a llama-server that is already running
    #[arg(long, global = true, value_name = "ADDRESS")]
    url: Option<String>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Does one task without the interface; without --write, only reads
    Run(run::Options),
    /// Undoes the changes of the latest request in this project
    Undo,
    /// Shows whether the model is ready and what the settings are
    Status,
    /// Installs the latest version of Kern
    Update,
    /// Opens the interface on a made-up project, with ready answers in place of the model
    Demo,
}

fn main() -> ExitCode {
    if let Ok(data) = config::data_folder() {
        Language::load(&data).set();
    }
    let cli = Cli::from_arg_matches(&translated(Cli::command()).get_matches()).unwrap_or_else(|error| error.exit());
    let result = Config::load().and_then(|mut config| {
        if cli.url.is_some() {
            // An address on the command line wins over a model that Kern would start by itself.
            config.url = cli.url;
            config.server.model = None;
        }
        match cli.command {
            None => tui::open(&cli.project, &config),
            Some(Command::Run(options)) => run::run(&cli.project, &config, &options),
            Some(Command::Undo) => undo(&cli.project),
            Some(Command::Status) => status(&cli.project, &config),
            Some(Command::Update) => update::run(),
            Some(Command::Demo) => demo::run(&config),
        }
    });
    result.unwrap_or_else(|error| {
        eprintln!("{}: {error}", t().error);
        ExitCode::FAILURE
    })
}

/// Puts the help in the person's language.
fn translated(mut command: clap::Command) -> clap::Command {
    for &(place, text) in t().help {
        command = match place.split_once('/') {
            None if place.is_empty() => command.about(text),
            None => command.mut_subcommand(place, |sub| sub.about(text)),
            Some(("", option)) => command.mut_arg(option, |arg| arg.help(text)),
            Some((sub, option)) => command.mut_subcommand(sub, |sub| sub.mut_arg(option, |arg| arg.help(text))),
        };
    }
    command
}

fn undo(project: &Path) -> Result<ExitCode, String> {
    let workspace = Workspace::new(project).map_err(|error| format!("{}: {error}", project.display()))?;
    match Journal::open(&config::data_folder()?, &workspace).undo(&workspace)? {
        None => println!("{}", t().nothing_to_undo),
        Some(report) => {
            println!("{}", (t().undone)(&report.label));
            report.restored.iter().for_each(|file| println!("  {}", (t().restored)(file)));
            report.deleted.iter().for_each(|file| println!("  {}", (t().deleted)(file)));
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn status(project: &Path, config: &Config) -> Result<ExitCode, String> {
    let texts = t();
    let line = |name: &str, value: &str| println!("{:<14}{value}", format!("{name}:"));
    line(texts.status_config, &config::file()?.display().to_string());
    line("sandbox", config.sandbox_state());
    let data = config::data_folder()?;
    let catalog = Catalog::new(config, &data, Vec::new());
    for extra in catalog.list(project) {
        let state = if catalog.is_on(&extra) { "" } else { texts.extra_off };
        match &extra {
            Extra::Skill { name, .. } => line("skill", &format!("{name}{state}")),
            Extra::Web => line("web", if state.is_empty() { texts.web_on } else { texts.web_off }),
            Extra::Server { name, tools: 0 } => line("mcp", &format!("{name}{state}")),
            Extra::Server { name, tools } => line("mcp", &format!("{name}, {}{state}", (texts.tools)(*tools))),
        }
    }
    let models = Models::new(config, &data);
    let machine = models.machine();
    line(texts.status_computer, &models::computer(machine));
    let best = models::recommend(machine);
    line(texts.status_advice, &format!("{} ({})", best.name, best.page));
    if machine.server {
        let build = kern_llm::build(models.binary()).map(|number| format!(" (build {number})")).unwrap_or_default();
        line("llama-server", &format!("{}{build}", models.binary().display()));
    } else {
        line("llama-server", texts.no_server);
    }
    if let Some(options) = models.options() {
        let found = options.model.is_file();
        let state = if found { texts.opens_by_itself } else { texts.file_not_found };
        line(texts.status_model, &format!("{} ({state})", options.model.display()));
        line(texts.status_context, &format!("{} tokens", options.context));
        return Ok(if found { ExitCode::SUCCESS } else { ExitCode::FAILURE });
    }
    let backend = HttpBackend::at(models.endpoint());
    if !backend.healthy() {
        line(texts.status_server, &format!("{} ({})", backend.url(), texts.not_answering));
        return Ok(ExitCode::FAILURE);
    }
    line(texts.status_server, backend.url());
    line(texts.status_model, &backend.model_name().unwrap_or_else(|| texts.unnamed.into()));
    let window = backend.context_window().map_or(texts.unknown.into(), |tokens| format!("{tokens} tokens"));
    line(texts.status_context, &window);
    Ok(ExitCode::SUCCESS)
}

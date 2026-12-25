//! The interface in the terminal.

pub mod app;
pub mod art;
mod editor;
pub mod picker;
pub mod star;
pub mod tabs;
mod text;
mod theme;
mod turns;
mod view;
pub mod worker;

use std::io::{IsTerminal, stdin, stdout};
use std::path::Path;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use std::{fs, io, panic};

use kern_llm::{Backend, Cancel, Error, HttpBackend, LocalServer, Request, ServerOptions, Turn};
use ratatui::DefaultTerminal;
use ratatui::crossterm::cursor::Hide;
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, KeyEventKind,
    MouseEventKind,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};

pub use self::tabs::Shared;
use self::tabs::{MakeSandbox, Tabs};
use crate::config::{self, Config};
use crate::extras::Catalog;
use crate::language::t;
use crate::models::Models;

/// How long keys can wait; also how often news from the agent are read.
const TICK: Duration = Duration::from_millis(40);
const FRAME: Duration = Duration::from_millis(100);

/// How long each drawing has been moving.
#[derive(Clone, Copy, Default)]
struct Clock {
    hole: Duration,
    star: Duration,
}

pub fn open(project: &Path, config: &Config) -> Result<ExitCode, String> {
    run(shared(config)?, project, config.mouse)
}

/// Everything that the tabs need to work with a real model.
pub fn shared(config: &Config) -> Result<Shared, String> {
    let data = config::data_folder()?;
    let mut settings = kern_core::Config::default();
    settings.max_output = config.max_output.unwrap_or(settings.max_output);
    settings.thinking = config.thinking.or(settings.thinking);
    let (models, file) = (Arc::new(Models::new(config, &data)), config::file()?);
    let described = models.clone();
    let held = config.sandbox_state();
    let about = Arc::new(move || {
        let (name, source) = described.about();
        (name, format!("{source}\n{held}\n{}", (t().config_at)(&file.display().to_string())))
    });
    let lazy = Arc::new(LazyModel::new(models.clone()));
    Ok(Shared {
        model: lazy.clone(),
        settings,
        cut: config.cut(),
        sandbox: sandbox(config, &data),
        extras: Arc::new(Catalog::new(config, &data, Vec::new())),
        about,
        models: Some(models),
        prepare: Arc::new(move |cancel| lazy.prepare(cancel)),
        data,
    })
}

pub fn sandbox(config: &Config, data: &Path) -> MakeSandbox {
    let (config, data) = (config.clone(), data.to_path_buf());
    Box::new(move || config.sandbox(&data))
}

pub fn run(shared: Shared, project: &Path, mouse: bool) -> Result<ExitCode, String> {
    if !stdin().is_terminal() || !stdout().is_terminal() {
        return Err(t().needs_terminal.into());
    }
    fs::create_dir_all(&shared.data).map_err(|error| format!("{}: {error}", shared.data.display()))?;
    let mut tabs = Tabs::new(shared, project)?;
    tabs.app().welcome();

    let mut terminal = ratatui::try_init().map_err(|error| error.to_string())?;
    let modes = Modes::enter(mouse);
    let result = watch(&mut terminal, &mut tabs);
    drop(modes);
    ratatui::restore();
    tabs.quit();
    result.map_err(|error| error.to_string())?;
    Ok(ExitCode::SUCCESS)
}

/// What the terminal does only while the interface is open. A terminal left in these modes is unusable,
/// so they end even if Kern breaks.
struct Modes;

impl Modes {
    fn enter(mouse: bool) -> Self {
        let before = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            Self::leave();
            before(info);
        }));
        // Without this, each pasted line would be sent as a message.
        let _ = execute!(stdout(), EnableBracketedPaste);
        if mouse {
            let _ = execute!(stdout(), EnableMouseCapture);
        }
        Self
    }

    fn leave() {
        let _ = execute!(stdout(), DisableMouseCapture, DisableBracketedPaste);
    }
}

impl Drop for Modes {
    fn drop(&mut self) {
        Self::leave();
    }
}

fn watch(terminal: &mut DefaultTerminal, tabs: &mut Tabs) -> io::Result<()> {
    let mut clock = Clock::default();
    let mut drawn: Option<Instant> = None;
    let mut changed = true;
    while !tabs.app().quit {
        changed |= tabs.receive();
        let since = drawn.map_or(FRAME, |drawn| drawn.elapsed());
        let marks = tabs.marks();
        let app = tabs.app();
        let moving = app.animated() || app.star_moves();
        if changed || (since >= FRAME && (moving || app.ticking() || marks.iter().any(|mark| mark.twinkle.is_some()))) {
            if app.animated() {
                clock.hole += since.min(FRAME);
            }
            if moving {
                clock.star += since.min(FRAME);
            }
            app.tick();
            drawn = Some(Instant::now());
            // Shown all at once, so neither the cursor nor half a picture flickers.
            execute!(stdout(), BeginSynchronizedUpdate, Hide)?;
            let current = tabs.current;
            terminal.draw(|frame| view::draw(frame, tabs.app(), &marks, current, clock))?;
            execute!(stdout(), EndSynchronizedUpdate)?;
            changed = false;
        }
        // Everything already typed is handled before drawing again, or a paste would crawl.
        let mut wait = TICK;
        while !tabs.app().quit && event::poll(wait)? {
            let app = tabs.app();
            match event::read()? {
                event::Event::Key(key) if key.kind != KeyEventKind::Release => app.key(key),
                event::Event::Paste(text) => app.paste(&text),
                // The pointer passing over the window is not a reason to draw again.
                event::Event::Mouse(mouse) => {
                    let useful = app.mouse(mouse);
                    changed |= useful;
                    wait = Duration::ZERO;
                    // What is on the screen must match before the next click.
                    if matches!(mouse.kind, MouseEventKind::Down(_)) {
                        break;
                    }
                    continue;
                }
                _ => {}
            }
            tabs.obey();
            changed = true;
            wait = Duration::ZERO;
        }
        tabs.obey();
    }
    Ok(())
}

/// Opens the model on the first request, so looking at an old conversation costs no memory.
struct LazyModel {
    models: Arc<Models>,
    /// With how it was opened.
    server: Mutex<Option<(ServerOptions, LocalServer)>>,
    backend: Mutex<Arc<HttpBackend>>,
}

impl LazyModel {
    fn new(models: Arc<Models>) -> Self {
        let backend = Mutex::new(Arc::new(HttpBackend::new(models.url())));
        Self { models, server: Mutex::default(), backend }
    }

    fn prepare(&self, cancel: &Cancel) -> Result<(), Error> {
        let mut server = self.server.lock().unwrap();
        let options = self.models.options();
        if server.as_ref().map(|(options, _)| options) != options.as_ref() || !self.backend().healthy() {
            // Stops one that no longer answers, or has another model, before opening the next: both may not fit.
            *server = None;
            if let Some(options) = options {
                let opened = LocalServer::start(&options, cancel)?;
                *server = Some((options, opened));
            }
        }
        let url = server.as_ref().map_or(self.models.url(), |(_, server)| server.url());
        // A new one each time, because the person may restart their server with another model.
        *self.backend.lock().unwrap() = Arc::new(HttpBackend::new(url));
        Ok(())
    }

    fn backend(&self) -> Arc<HttpBackend> {
        self.backend.lock().unwrap().clone()
    }
}

impl Backend for LazyModel {
    fn chat(&self, request: &Request, cancel: &Cancel, on_text: &mut dyn FnMut(&str)) -> Result<Turn, Error> {
        self.backend().chat(request, cancel, on_text)
    }

    fn yes_or_no(&self, messages: &[kern_llm::Message], cancel: &Cancel) -> Option<f64> {
        self.backend().yes_or_no(messages, cancel)
    }

    fn count_prompt(&self, messages: &[kern_llm::Message], tools: &[serde_json::Value]) -> Option<usize> {
        self.backend().count_prompt(messages, tools)
    }

    fn context_window(&self) -> Option<usize> {
        self.backend().context_window()
    }

    fn model_name(&self) -> Option<String> {
        self.backend().model_name()
    }
}

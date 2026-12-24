//! The interface in the terminal.

mod app;
mod art;
mod editor;
mod picker;
mod star;
mod tabs;
mod text;
mod theme;
mod turns;
mod view;
mod worker;

use std::io::{IsTerminal, stdin, stdout};
use std::path::Path;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use std::{fs, io, panic};

use kern_llm::{Backend, Cancel, Error, HttpBackend, LocalServer, Request, Turn};
use ratatui::DefaultTerminal;
use ratatui::crossterm::cursor::Hide;
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, KeyEventKind,
    MouseEventKind,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};

pub use self::tabs::Shared;
use self::tabs::Tabs;
use crate::config::{self, Config};
use crate::language::t;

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
    let data = config::data_folder()?;
    let mut settings = kern_core::Config::default();
    settings.max_output = config.max_output.unwrap_or(settings.max_output);
    settings.thinking = config.thinking.or(settings.thinking);
    let (model, url, file) = (config.server.model.clone(), config.url().to_string(), config::file()?);
    let about = Arc::new(move || {
        let texts = t();
        let (name, source) = match &model {
            Some(path) => {
                let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                (name, format!("{}\n{}", path.display(), texts.opens_on_demand))
            }
            None => (texts.server_model.into(), (texts.server_at)(&url)),
        };
        (name, format!("{source}\n{}", (texts.config_at)(&file.display().to_string())))
    });
    let lazy = Arc::new(LazyModel::new(config, &data));
    let shared = Shared {
        data,
        model: lazy.clone(),
        settings,
        external: Vec::new(),
        about,
        prepare: Arc::new(move |cancel| lazy.prepare(cancel)),
    };
    run(shared, project, config.mouse)
}

pub fn run(shared: Shared, project: &Path, mouse: bool) -> Result<ExitCode, String> {
    if !stdin().is_terminal() || !stdout().is_terminal() {
        return Err(t().needs_terminal.into());
    }
    fs::create_dir_all(&shared.data).map_err(|error| format!("{}: {error}", shared.data.display()))?;
    let mut tabs = Tabs::new(shared, project)?;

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
    url: String,
    options: Option<kern_llm::ServerOptions>,
    server: Mutex<Option<LocalServer>>,
    backend: Mutex<Arc<HttpBackend>>,
}

impl LazyModel {
    fn new(config: &Config, data: &Path) -> Self {
        let backend = Mutex::new(Arc::new(HttpBackend::new(config.url())));
        Self { url: config.url().into(), options: config.server.options(data), server: Mutex::default(), backend }
    }

    fn prepare(&self, cancel: &Cancel) -> Result<(), Error> {
        let mut server = self.server.lock().unwrap();
        if let Some(options) = &self.options
            && !(server.is_some() && self.backend().healthy())
        {
            *server = None; // stops one that no longer answers
            *server = Some(LocalServer::start(options, cancel)?);
        }
        let url = server.as_ref().map_or(self.url.as_str(), LocalServer::url);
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

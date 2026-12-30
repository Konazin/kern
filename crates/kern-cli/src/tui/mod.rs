//! The interface in the terminal.

pub mod app;
pub mod art;
mod clipboard;
mod editor;
mod highlight;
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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use std::{fs, io, panic, thread};

use kern_llm::{Abilities, Backend, Cancel, Error, HttpBackend, LocalServer, Piece, Request, ServerOptions, Turn};
use ratatui::DefaultTerminal;
use ratatui::crossterm::cursor::Hide;
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, KeyEventKind,
    MouseEventKind,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};

use self::clipboard::Copier;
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
    let settings = config.agent(&data);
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
        internet: config.internet(&data),
        timeouts: config.timeouts(),
        task_list: config.task_list,
        cut: config.cut(),
        sandbox: sandbox(config, &data),
        extras: Arc::new(Catalog::new(config, &data, Vec::new())),
        about,
        models: Some(models),
        prepare: Arc::new(move |cancel| lazy.prepare(cancel)),
        data,
    })
}

/// How long something took, to be read at a glance.
pub fn clock_time(time: Duration) -> String {
    match time.as_secs().max(1) {
        seconds @ ..60 => format!("{seconds}s"),
        seconds => format!("{}min{:02}s", seconds / 60, seconds % 60),
    }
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
    // Without this, `kill` or closing the window would leave the model and the person's commands running.
    let _ = ctrlc::set_handler(|| {
        CLOSING.store(true, Ordering::Relaxed);
        thread::sleep(LAST_RESORT);
        std::process::exit(1);
    });
    let result = watch(&mut terminal, &mut tabs);
    drop(modes);
    let closing = CLOSING.load(Ordering::Relaxed);
    let _ = ratatui::try_restore(); // the window may be gone
    tabs.quit();
    if !closing {
        result.map_err(|error| error.to_string())?;
    }
    Ok(ExitCode::SUCCESS)
}

/// The system asked Kern to end.
static CLOSING: AtomicBool = AtomicBool::new(false);
/// How long an orderly end may take after that.
const LAST_RESORT: Duration = Duration::from_secs(10);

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
    let mut copier = Copier::default();
    while !tabs.app().quit && !CLOSING.load(Ordering::Relaxed) {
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
        if let Some(text) = tabs.app().copied.take().filter(|text| !text.trim().is_empty()) {
            let copied = copier.copy(&text);
            tabs.app().tell(if copied { t().copied } else { t().not_copied });
            changed = true;
        }
        // Everything already typed is handled before drawing again, or a paste would crawl.
        let mut wait = TICK;
        while !tabs.app().quit && typed(wait)? {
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
                    if matches!(mouse.kind, MouseEventKind::Down(_) | MouseEventKind::Up(_)) {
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

/// Whether there is something to read from the terminal, waiting for it. Once the window is gone `crossterm` would look
/// for the next key forever, so it is only asked while there is a window.
fn typed(wait: Duration) -> io::Result<bool> {
    if gone(Duration::ZERO) {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    if !cfg!(unix) || wait.is_zero() {
        return event::poll(wait);
    }
    // It may have read more than it has told so far.
    if event::poll(Duration::ZERO)? {
        return Ok(true);
    }
    if gone(wait) { Err(io::ErrorKind::UnexpectedEof.into()) } else { event::poll(Duration::ZERO) }
}

/// Waits for a key and tells whether the window closed instead.
#[cfg(unix)]
fn gone(wait: Duration) -> bool {
    let mut keys = libc::pollfd { fd: libc::STDIN_FILENO, events: libc::POLLIN, revents: 0 };
    // SAFETY: one valid entry, which outlives the call.
    unsafe { libc::poll(&raw mut keys, 1, wait.as_millis() as libc::c_int) };
    if keys.revents & libc::POLLNVAL != 0 {
        thread::sleep(wait); // this system cannot wait for a terminal
    }
    keys.revents & libc::POLLHUP != 0
}

#[cfg(not(unix))]
fn gone(_: Duration) -> bool {
    false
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
        let backend = Mutex::new(Arc::new(HttpBackend::at(models.endpoint())));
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
        let backend = match &*server {
            Some((_, server)) => HttpBackend::new(server.url()),
            None => HttpBackend::at(self.models.endpoint()),
        };
        // A new one each time, because the person may restart their server with another model.
        *self.backend.lock().unwrap() = Arc::new(backend);
        Ok(())
    }

    fn backend(&self) -> Arc<HttpBackend> {
        self.backend.lock().unwrap().clone()
    }
}

impl Backend for LazyModel {
    fn chat(&self, request: &Request, cancel: &Cancel, on_piece: &mut dyn FnMut(Piece)) -> Result<Turn, Error> {
        self.backend().chat(request, cancel, on_piece)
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

    /// Asked while nothing is running too, so a new look each time: the person may have changed the model.
    fn abilities(&self) -> Option<Abilities> {
        self.backend().again().abilities()
    }
}

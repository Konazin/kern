//! Joins the window to Kern: what the person does goes to the open tab, and what the tab has to show comes back.

use std::cell::RefCell;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use kern_cli::language::{Language, t};
use kern_cli::persona::{Knows, Persona, Voice};
use kern_cli::sessions::{Store, age};
use kern_cli::tui::app::{Action, App, Block, Choice as Answer, Entry, Question, Work};
use kern_cli::tui::picker::{Item, Kind};
use kern_cli::tui::star::{Stage, facts, glow};
use kern_cli::tui::tabs::Tabs;
use kern_cli::tui::worker::Level;
use kern_cli::tui::{Shared, clock_time};
use kern_cli::{config, explain, models, projects};
use kern_llm::{Machine, Message, ModelFile, Thinking, estimate_tokens};
use kern_tools::{Approval, Decision, Extra as Addition, Workspace};
use slint::winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent};
use slint::{
    Color, ComponentHandle, Image, Model, ModelRc, Rgb8Pixel, Rgba8Pixel, SharedPixelBuffer, SharedString, Timer,
    TimerMode, VecModel,
};

use crate::browse::browse;
use crate::console::{Console, Mouse};
use crate::disc::{Disc, Ramp, WIDTH, hex, mix};
use crate::opening::Opening;
use crate::palette::{THEMES, Theme};
use crate::pieces::Fold;
use crate::setup::{self, Setup};
use crate::side::{Place, Side};
use crate::sky::Sky;
use crate::sound::Sound;
use crate::tell::tell;
use crate::words::{Words, words};
use crate::work;
use crate::{
    Ask, Bit, Changed, Choice, DiffLine, Ending, Extra, Line, Look, Main, Mode, Moment, Offer, Piece, PieceKind, Row,
    RowKind, Run, Say, Setting, View,
};
use crate::{console, pieces};

/// Enough for news while a model works.
const TICK: Duration = Duration::from_millis(40);
/// The same while nothing happens.
const REST: Duration = Duration::from_millis(100);
/// An answer grows this often. The time saved goes to the model, which may be on the same processor.
const LIVE: Duration = Duration::from_millis(80);
/// A program that writes without stopping is shown this often.
const CONSOLE: Duration = Duration::from_millis(33);
/// What nobody announces shows up after this long.
const REVIEW: Duration = Duration::from_secs(1);
/// How long after a change of screen its memory goes back to the system.
const TIDY: Duration = Duration::from_secs(2);
/// While the black hole is on the screen.
const SMOOTH: Duration = Duration::from_millis(16);
/// The same, on a computer that cannot keep up.
const MODEST: Duration = Duration::from_millis(33);
/// A star takes this many pictures to go around. Each is drawn once, when its time comes.
const STAR: Duration = Duration::from_millis(125);
const STAR_TURN: usize = 32;
/// As in the side bar.
const STAR_SIZE: f32 = 30.0;
/// A full turn of the extensions around the hole.
const ORBIT: f32 = 90.0;
// What the person chose is a file with a word, or one that exists or not.
const THEME: &str = "window-theme";
const OPENING: &str = "window-opening";
const STILL: &str = "window-still";
const QUIET: &str = "window-quiet";
const DETAILS: &str = "window-details";
/// The hole beside the message box, in points, and how often it moves while the model works.
const HOLE: f32 = 106.0;
const BREATH: Duration = Duration::from_millis(90);
/// The hole of the first use, which is large and soft.
const DRIFT: Duration = Duration::from_millis(66);
const GREEN: u32 = 0x7be0a4;
const RED: u32 = 0xff9a7a;
const NIGHT: [f32; 3] = hex(0x050304);
const WHITE: [f32; 3] = hex(0xffffff);
const WAITING: Ramp = [NIGHT, hex(0x42300f), hex(0xc98a1f), hex(0xffd98a), WHITE];
/// For the theme that is already amber.
const WAITING_BLUE: Ramp = [NIGHT, hex(0x0a2a52), hex(0x3d86cc), hex(0xb3dbff), WHITE];
const READY: Ramp = [NIGHT, hex(0x0d2f1e), hex(0x3f9d6b), hex(0xa8ecc6), WHITE];
const FAILED: Ramp = [NIGHT, hex(0x4a160a), hex(0xd4553a), hex(0xffc4ae), WHITE];
/// Pictures of the opening before deciding whether they take too long, and how long that is.
const TRIAL: u32 = 12;
const SLOW: Duration = Duration::from_millis(28);
/// More pixels than this are drawn with squares of them.
const PIXELS: f32 = 2_600_000.0;

/// The pictures of the opening are large. Without this, the allocator would keep their memory for later.
fn give_back() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> i32;
        }
        // SAFETY: it takes no pointers, and glibc lets any thread call it at any time.
        unsafe { malloc_trim(0) };
    }
}

/// Without a window to pick folders, the system gives up at once.
const GAVE_UP: Duration = Duration::from_millis(400);
/// Old messages that stay on the screen.
const PIECES: usize = 400;
/// They leave in groups, since each time one leaves all of the others move.
const GROUP: usize = 100;

/// What a list shows, changed only where it is different, so only that is drawn again.
struct List<T>(Rc<VecModel<T>>);

impl<T: Clone + PartialEq + 'static> List<T> {
    fn new() -> Self {
        Self(Rc::default())
    }

    fn model(&self) -> ModelRc<T> {
        self.0.clone().into()
    }

    fn set(&self, new: Vec<T>) {
        self.set_from(0, new);
    }

    /// The same, but what comes before `start` stays as it is.
    fn set_from(&self, start: usize, new: Vec<T>) {
        while self.0.row_count() > start + new.len() {
            self.0.remove(self.0.row_count() - 1);
        }
        for (i, item) in (start..).zip(new) {
            match self.0.row_data(i) {
                None => self.0.push(item),
                Some(old) if old != item => self.0.set_row_data(i, item),
                Some(_) => {}
            }
        }
    }
}

struct Lists {
    rows: List<Row>,
    pieces: List<Piece>,
    lines: List<DiffLine>,
    files: List<Changed>,
    choices: List<Choice>,
    sides: List<SharedString>,
    extras: List<Extra>,
    bits: List<Bit>,
    modes: List<Mode>,
    ideas: List<SharedString>,
    settings: List<Setting>,
    console: List<Line>,
    moments: List<Moment>,
    offers: List<Offer>,
}

/// What Kern is doing, which gives its color to the hole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mood {
    Working,
    Waiting,
    Ready,
    Failed,
}

struct Star {
    stage: Stage,
    image: Image,
}

/// Memory that the chosen model needs, kept because it is read from its file.
struct Weight {
    key: (PathBuf, Option<usize>),
    text: SharedString,
    used: f32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Talk,
    Extras,
    Settings,
}

/// What a folder is picked for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Folder {
    Project,
    Models,
}

/// The folder, if any, and how long the person took.
type Picked = (Folder, Option<PathBuf>, Duration);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Knob {
    Model,
    Context,
    Thinking,
    Voice,
    Knows,
    Words,
    StepLimit,
    Internet,
    Colors,
    Opening,
    Motion,
    Details,
    Notices,
    Language,
    FirstUse,
}

/// One line of the page of settings.
#[derive(Clone, Debug, PartialEq)]
struct Set {
    knob: Knob,
    group: &'static str,
    name: &'static str,
    about: String,
    options: Vec<&'static str>,
    /// The options are colors.
    dots: bool,
    /// Nothing is chosen in a line with a button.
    chosen: Option<usize>,
}

/// Whether Kern opens with its opening, in the order of the settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Entrance {
    Off,
    Silent,
    Loud,
}

impl Entrance {
    const ALL: [(Self, &str); 3] = [(Self::Off, ""), (Self::Silent, "silent"), (Self::Loud, "loud")];
}

/// The opening while it is on the screen.
struct Show {
    /// It waits for the size of the window.
    opening: Option<Opening>,
    sound: Option<Sound>,
    shrink: usize,
    size: (u32, u32),
    /// Pictures drawn, and the time they took.
    drawn: u32,
    spent: Duration,
}

pub struct Gui {
    tabs: Tabs,
    ui: slint::Weak<Main>,
    lists: Lists,
    side: Side,
    places: Vec<Place>,
    /// The entry of the conversation that each piece came from.
    owners: Vec<usize>,
    /// What each entry looked like when it was drawn, and how many pieces it made.
    marks: Vec<(u64, usize)>,
    /// Pieces from the start that are not on the screen.
    cut: usize,
    /// Something changed and is not on the screen yet.
    due: bool,
    shown_at: Instant,
    /// When memory goes back to the system.
    tidy: Option<Instant>,
    /// Extras that are on, and when they were counted, because it takes reading folders.
    extras_on: Option<(usize, Instant)>,
    /// The pictures of the first screen, kept so that they are not made again for each frame.
    name: Option<SharedPixelBuffer<Rgb8Pixel>>,
    hole: Option<SharedPixelBuffer<Rgba8Pixel>>,
    data: PathBuf,
    demo: bool,
    page: Page,
    /// Its place in the list of themes.
    theme: usize,
    entrance: Entrance,
    /// Until the opening ends.
    premiere: Option<Show>,
    /// The hole does not turn.
    still: bool,
    /// No notices of the system.
    quiet: bool,
    /// Whether each project was working, and waiting for the person.
    before: Vec<(PathBuf, bool, bool)>,
    /// The conversation whose menu was opened.
    held: Option<(usize, u64)>,
    /// The window of the system that picks a folder is open.
    picking: Option<Receiver<Picked>>,
    settings: Vec<Set>,
    sky: Option<Sky>,
    small: Disc,
    turn: f32,
    stars: Vec<Star>,
    /// The pictures of the stars that move.
    films: Vec<(Stage, Vec<Option<Image>>)>,
    star_at: Instant,
    born: Instant,
    last: Instant,
    /// Whether the person is using this window and not another one.
    active: bool,
    /// Average time between two pictures of the hole.
    pace: Duration,
    modest: bool,
    /// Sent when the hole has taken the name away.
    leaving: Option<String>,
    /// Sent as soon as the current task stops.
    next: Option<String>,
    /// The entry whose changes are on the side.
    shown: Option<usize>,
    /// Changes already seen in this conversation.
    changes: usize,
    language: Option<Language>,
    weight: Option<Weight>,
    /// One terminal for each project where the person opened it.
    consoles: Vec<(PathBuf, Console)>,
    /// The lines of the terminal on the screen.
    console_rows: Vec<Vec<console::Run>>,
    console_at: Instant,
    /// Parts of a change that the person refused, and the question that they belong to.
    refused: (Option<Instant>, Vec<usize>),
    /// A later look at the terminal is already set.
    console_due: bool,
    /// The choice of a model and of a folder, on the screen.
    setup: Option<Setup>,
    /// Steps show their results, and answers their speed.
    details: bool,
    /// Work that the person opened or closed, by its first entry, in this conversation.
    folds: (Option<PathBuf>, String, Vec<(usize, bool)>),
    /// The task on the screen was taken back.
    undone: bool,
    /// The hole beside the message box: its picture, its colors and when it last moved.
    hole_disc: Disc,
    hole_look: Option<(Mood, usize)>,
    hole_at: Instant,
    /// For each moment, whether files changed after it, and the conversation for which this was asked.
    later: ((usize, usize), Vec<bool>),
    /// The change whose code is on the screen.
    code: u64,
}

/// Yes, and yes from now on.
fn answers(question: &Question) -> (&'static str, &'static str) {
    let (texts, ask) = (t(), &words().ask);
    match question.request {
        Approval::Write { .. } => (ask.do_it, texts.apply_all.0),
        Approval::Verify { builds, .. } => (if builds { ask.build_it } else { ask.test_it }, texts.always_here.0),
        Approval::Command { .. } | Approval::Internet { .. } => (ask.run_it, texts.always_here.0),
        Approval::External { .. } => (texts.use_it, texts.always_tool.0),
        Approval::Commit { .. } => (words().commit, ""),
    }
}

fn question_title(question: &Question) -> String {
    let ask = &words().ask;
    match &question.request {
        Approval::Write { diff, .. } => if work::creates(diff) { ask.create } else { ask.change }.into(),
        Approval::Command { .. } => ask.run.into(),
        Approval::Internet { .. } => ask.internet.into(),
        Approval::Verify { builds, .. } => if *builds { ask.build } else { ask.test }.into(),
        Approval::External { tool, .. } => (ask.tool)(tool),
        Approval::Commit { .. } => ask.save.into(),
    }
}

/// The question as it shows in the conversation.
fn asked(question: &Question) -> Ask {
    let (yes, always) = answers(question);
    let (text, note) = question_text(question);
    let mut ask = Ask {
        title: question_title(question).into(),
        risky: question.risky,
        yes: yes.into(),
        always: always.into(),
        no: words().ask.no.into(),
        can_change: question.explainable(),
        ..Ask::default()
    };
    match &question.request {
        Approval::Write { path, diff, .. } => {
            let count = |sign| diff.lines().skip(2).filter(|line| line.starts_with(sign)).count();
            let said = &words().ask;
            let about = match work::creates(diff) {
                true => (said.creates)(path, count('+')),
                false => (said.changes)(path, count('+'), count('-')),
            };
            (ask.about, ask.has_code) = (about.into(), true);
        }
        Approval::Commit { .. } => (ask.about, ask.note) = (text.into(), note.into()),
        _ => (ask.command, ask.note) = (text.into(), note.into()),
    }
    if let Some(score) = question.score {
        let score = (t().score)(score.into());
        ask.note = if ask.note.is_empty() { score } else { format!("{} · {score}", ask.note) }.into();
    }
    ask
}

/// What the person has to read before answering, and what Kern says about it.
fn question_text(question: &Question) -> (String, String) {
    match &question.request {
        Approval::Write { .. } => Default::default(),
        Approval::Command { command } | Approval::Verify { command, .. } => (command.clone(), question.note.into()),
        Approval::Internet { command } => (command.clone(), t().internet_why.into()),
        Approval::External { source, arguments, .. } => (arguments.clone(), explain::outside(source)),
        Approval::Commit { message, paths, summary } => {
            (message.clone(), if summary.trim().is_empty() { paths.join("\n") } else { summary.clone() })
        }
    }
}

fn thousands(tokens: usize) -> String {
    let mark = if Language::current() == Language::English { "," } else { "." };
    if tokens < 1000 { tokens.to_string() } else { format!("{}{mark}{:03}", tokens / 1000, tokens % 1000) }
}

/// Where the latest task begins.
fn latest_task(app: &App) -> usize {
    app.entries.iter().rposition(|entry| matches!(entry.block, Block::User(_))).unwrap_or(0)
}

/// Only the path of a step that changed files has a diff.
fn latest_change(app: &App) -> Option<usize> {
    app.entries.iter().rposition(|entry| matches!(entry.block, Block::Step { diff: Some(_), .. }))
}

/// The files that the task of this entry changed: the latest entry of each, and all of its lines.
fn changed_files(app: &App, index: usize) -> Vec<(usize, &str, Vec<DiffLine>)> {
    let asks = |entry: &Entry| matches!(entry.block, Block::User(_));
    let start = app.entries[..index].iter().rposition(asks).unwrap_or(0);
    let end = app.entries[index..].iter().position(asks).map_or(app.entries.len(), |more| index + more);
    let mut files: Vec<(usize, &str, Vec<DiffLine>)> = Vec::new();
    for (index, entry) in app.entries.iter().enumerate().take(end).skip(start) {
        let Block::Step { target, diff: Some(diff), .. } = &entry.block else { continue };
        let lines = pieces::diff(diff);
        match files.iter_mut().find(|(_, path, _)| path == target) {
            Some((latest, _, before)) => {
                *latest = index;
                before.push(DiffLine { code: "⋮".into(), ..DiffLine::default() });
                before.extend(lines);
            }
            None => files.push((index, target, lines)),
        }
    }
    files
}

fn sized(lines: &[DiffLine]) -> [SharedString; 2] {
    [("+", "+"), ("−", "-")]
        .map(|(mark, sign)| format!("{mark}{}", lines.iter().filter(|line| line.sign == sign).count()).into())
}

impl Gui {
    pub fn new(shared: Shared, project: &Path, demo: bool, ui: &Main) -> Result<Self, String> {
        fs::create_dir_all(&shared.data).map_err(|error| format!("{}: {error}", shared.data.display()))?;
        let data = shared.data.clone();
        let mut tabs = Tabs::new(shared, project)?;
        let root = tabs.app().root().to_path_buf();
        let mut side = Side::new(&data, &root, demo);
        side.projects[0].open = true;
        let models = tabs.app().info.models.clone().filter(|models| models.missing());
        let setup = models.map(|models| Setup::new(Some(models), &data));
        let [still, quiet, details] = [STILL, QUIET, DETAILS].map(|name| data.join(name).exists());
        let theme = match fs::read_to_string(data.join(THEME)) {
            // Before there were more themes, the file only existed for this one.
            Ok(key) if key.is_empty() => 1,
            Ok(key) => THEMES.iter().position(|theme| theme.key == key.trim()).unwrap_or(0),
            Err(_) => 0,
        };
        let entrance = fs::read_to_string(data.join(OPENING)).unwrap_or_default();
        let entrance =
            Entrance::ALL.iter().find(|(_, key)| *key == entrance.trim()).map_or(Entrance::Off, |(way, _)| *way);
        let show = Show { opening: None, sound: None, shrink: 1, size: (0, 0), drawn: 0, spent: Duration::ZERO };
        ui.set_opening(entrance != Entrance::Off);
        let lists = Lists {
            rows: List::new(),
            pieces: List::new(),
            lines: List::new(),
            files: List::new(),
            choices: List::new(),
            sides: List::new(),
            extras: List::new(),
            bits: List::new(),
            modes: List::new(),
            ideas: List::new(),
            settings: List::new(),
            console: List::new(),
            moments: List::new(),
            offers: List::new(),
        };
        ui.set_rows(lists.rows.model());
        ui.set_pieces(lists.pieces.model());
        ui.set_panel_lines(lists.lines.model());
        ui.set_panel_files(lists.files.model());
        ui.set_choices(lists.choices.model());
        ui.set_sides(lists.sides.model());
        ui.set_extras(lists.extras.model());
        ui.set_bits(lists.bits.model());
        ui.set_modes(lists.modes.model());
        ui.set_ideas(lists.ideas.model());
        ui.set_settings(lists.settings.model());
        ui.set_console_lines(lists.console.model());
        ui.set_moments(lists.moments.model());
        ui.set_offers(lists.offers.model());
        let now = Instant::now();
        let mut gui = Self {
            tabs,
            ui: ui.as_weak(),
            lists,
            side,
            places: Vec::new(),
            owners: Vec::new(),
            marks: Vec::new(),
            cut: 0,
            due: true,
            shown_at: Instant::now(),
            tidy: Some(Instant::now()),
            extras_on: None,
            name: None,
            hole: None,
            data,
            demo,
            page: Page::Talk,
            theme,
            entrance,
            premiere: (entrance != Entrance::Off).then_some(show),
            still,
            quiet,
            before: Vec::new(),
            held: None,
            picking: None,
            settings: Vec::new(),
            sky: None,
            small: Disc::new(432, &THEMES[theme].ramp),
            turn: 0.0,
            stars: Vec::new(),
            films: Vec::new(),
            star_at: now,
            born: now,
            last: now,
            active: true,
            pace: SMOOTH,
            modest: false,
            leaving: None,
            next: None,
            shown: None,
            changes: 0,
            language: None,
            weight: None,
            consoles: Vec::new(),
            console_rows: Vec::new(),
            console_at: now,
            console_due: false,
            refused: (None, Vec::new()),
            setup,
            details,
            folds: Default::default(),
            undone: false,
            hole_disc: Disc::new(HOLE as u32, &THEMES[theme].ramp),
            hole_look: None,
            hole_at: now,
            later: Default::default(),
            code: 0,
        };
        gui.paint_theme();
        Ok(gui)
    }

    fn ui(&self) -> Main {
        self.ui.unwrap()
    }

    fn theme(&self) -> &'static Theme {
        &THEMES[self.theme]
    }

    fn ideas(&self) -> [&'static str; 3] {
        if self.demo { words().demo_ideas } else { words().ideas }
    }

    pub fn quit(self) {
        self.tabs.quit();
    }

    // ---------------------------------------------------------------- what the person does

    /// Does what was asked of the tab, and shows it right away.
    fn act(&mut self, action: Action) {
        self.tabs.app().act(action);
        self.settle();
    }

    fn settle(&mut self) {
        self.tabs.obey();
        self.show();
    }

    fn new_chat(&mut self) {
        self.page = Page::Talk;
        (self.setup, self.leaving) = (None, None);
        if !self.tabs.app().at_home() {
            self.tabs.app().act(Action::New);
        }
        if let Some(sky) = &mut self.sky
            && sky.grown < 0.5
        {
            sky.replay();
        }
        self.settle();
        self.ui().invoke_focus_box();
    }

    fn search(&mut self) {
        let app = self.tabs.app();
        app.open_commands();
        // Conversations come after the commands, and appear when the person writes.
        let project = app.info.project.clone();
        let chats: Vec<Item> = app
            .sessions
            .iter()
            .map(|s| Item { label: s.title.clone(), detail: project.clone(), action: Action::Open(s.id) })
            .collect();
        if let Some(picker) = &mut app.picker {
            // These only make sense in a terminal.
            picker.items.retain(|item| !matches!(item.action, Action::Diff | Action::CloseTab));
            // Their keys mean something else here.
            for item in &mut picker.items {
                if matches!(item.action, Action::Quit | Action::Plan) {
                    item.detail = item.detail.split_whitespace().last().unwrap_or_default().into();
                }
            }
            picker.items.extend(chats);
        }
        self.show();
    }

    fn go(&mut self, project: usize) {
        let path = self.side.projects[project].path.clone();
        if self.tabs.app().root() != path {
            self.tabs.app().act(Action::OpenTab(path));
            self.tabs.obey();
        }
        self.page = Page::Talk;
        self.leaving = None;
    }

    fn pick_row(&mut self, row: usize) {
        match self.places.get(row).cloned() {
            Some(Place::Project(project)) => {
                let open = &mut self.side.projects[project].open;
                *open = !*open;
            }
            Some(Place::Chat { project, id, .. }) => {
                self.go(project);
                let app = self.tabs.app();
                if let Some(id) = id
                    && app.conversation() != Some(id)
                {
                    app.act(Action::Open(id));
                }
                self.ui().invoke_to_end();
            }
            _ => {}
        }
        self.settle();
    }

    /// The small button of a row: pins a conversation, or starts one in the project.
    fn more_row(&mut self, row: usize) {
        match self.places.get(row).cloned() {
            Some(Place::Project(project)) => {
                self.go(project);
                self.side.projects[project].open = true;
                self.new_chat();
            }
            Some(Place::Chat { project, id: Some(id), .. }) => {
                if let Err(error) = self.side.toggle_pin(project, id) {
                    self.tabs.app().tell((t().not_saved)(&error.to_string()));
                }
            }
            _ => {}
        }
        self.show();
    }

    fn send(&mut self) {
        let text = self.ui().get_draft().trim().to_string();
        if text.is_empty() || self.leaving.is_some() {
            return;
        }
        self.ui().set_draft("".into());
        self.submit(text);
    }

    fn submit(&mut self, text: String) {
        self.undone = false;
        let app = self.tabs.app();
        let ready = !app.info.models.as_ref().is_some_and(|models| models.missing());
        if app.at_home()
            && !app.busy()
            && ready
            && let Some(sky) = &mut self.sky
        {
            sky.swallow();
            self.leaving = Some(text);
            return;
        }
        app.editor.clear();
        app.editor.insert(&text);
        app.submit();
        self.ui().invoke_to_end();
        self.settle();
    }

    fn answer(&mut self, answer: Answer) {
        if answer == Answer::Explain {
            self.ui().invoke_focus_box();
        }
        let (asked, refused) = std::mem::take(&mut self.refused);
        let app = self.tabs.app();
        let this = app.question.as_ref().map(|question| question.since);
        match answer {
            Answer::Yes if !refused.is_empty() && asked == this => {
                let parts = match app.question.as_ref().map(|question| &question.request) {
                    Some(Approval::Write { diff, .. }) => diff.lines().filter(|line| line.starts_with("@@")).count(),
                    _ => 0,
                };
                app.answer(if refused.len() < parts { Decision::Part { refused } } else { false.into() });
            }
            _ => app.choose(answer),
        }
        self.settle();
    }

    fn send_now(&mut self) {
        let app = self.tabs.app();
        self.next = app.queued.take();
        app.stop();
        self.show();
    }

    fn set_mode(&mut self, mode: usize) {
        let app = self.tabs.app();
        if (mode == 3) != app.planning {
            app.act(Action::Plan);
        }
        if let Some(level) = [Level::Ask, Level::Edit, Level::Score].get(mode) {
            app.set_level(*level);
        }
        self.show();
    }

    fn typed(&mut self, text: &str) {
        let app = self.tabs.app();
        if let Some(picker) = &mut app.picker {
            picker.query.clear();
            picker.write(text);
            app.suggest();
        }
        self.show();
    }

    fn pick(&mut self, index: usize) {
        let mut stays = false;
        let app = self.tabs.app();
        if let Some(picker) = &mut app.picker {
            picker.selected = index;
            let action = picker.found().get(index).map(|item| item.action.clone());
            let page = match action {
                Some(Action::Extras) => Some(Page::Extras),
                Some(Action::Status) => Some(Page::Settings),
                _ => None,
            };
            if let Some(page) = page {
                app.picker = None;
                self.page = page;
                return self.show();
            }
            if action == Some(Action::FindModelFolder) {
                app.picker = None;
                return self.choose_folder(Folder::Models);
            }
            stays = matches!(
                action,
                Some(
                    Action::UseModel(_)
                        | Action::UseEndpoint { .. }
                        | Action::UseContext(_)
                        | Action::Think(_)
                        | Action::GetModel(_)
                        | Action::StopModel
                        | Action::Speak(_)
                )
            );
            app.pick();
        }
        let stays = self.page == Page::Settings && stays || self.tabs.app().picker.is_some();
        if !stays {
            self.page = Page::Talk;
        }
        self.settle_model();
        self.settle();
    }

    // ---------------------------------------------------------------- first use

    /// Goes on to the folder as soon as there is a model.
    fn settle_model(&mut self) {
        let ready = self.tabs.app().info.models.as_ref().is_none_or(|models| !models.missing());
        if let Some(setup) = &mut self.setup
            && ready
            && self.tabs.app().picker.is_none()
        {
            setup.settled = true;
        }
    }

    fn first_use(&mut self) {
        self.setup = Some(Setup::new(self.tabs.app().info.models.clone(), &self.data));
        self.page = Page::Talk;
    }

    fn get_offer(&mut self) {
        let Some(setup) = &mut self.setup else { return };
        let Some(model) = setup.offers.get(setup.chosen).copied() else { return };
        setup.problem.clear();
        setup.settled = true;
        if self.demo {
            setup.sham = Some(Instant::now());
        } else {
            self.tabs.app().act(Action::GetModel(model));
        }
        self.show();
    }

    /// A model that is already in the computer, or in a server.
    fn use_own(&mut self) {
        match &mut self.setup {
            Some(setup) if self.demo => setup.settled = true,
            _ => self.tabs.app().act(Action::Models),
        }
        self.show();
    }

    fn start(&mut self, way: i32) {
        let made = match way {
            _ if self.demo => return self.new_chat(),
            0 => return self.choose_folder(Folder::Project),
            1 => setup::new_project(),
            _ => setup::example(),
        };
        match made {
            Ok(folder) => {
                self.setup = None;
                self.tabs.app().act(Action::OpenTab(folder.clone()));
                self.tabs.obey();
                self.tabs.app().tell((words().first.made)(&projects::shown(&folder)));
            }
            Err(error) => self.tabs.app().tell((t().not_saved)(&error.to_string())),
        }
        self.show();
    }

    fn show_setup(&mut self, ui: &Main) {
        let (muted, words) = (self.theme().shift(0xbda5af), &words().first);
        let app = self.tabs.app();
        let coming = app.info.models.as_ref().and_then(|models| models.downloading());
        let missing = app.info.models.as_ref().is_some_and(|models| models.missing());
        let Some(setup) = &mut self.setup else { return };
        // It stopped before the end, and Kern said why in the conversation.
        if setup.settled && missing && coming.is_none() {
            setup.settled = false;
            if let Some(Block::Error(text)) = app.entries.last().map(|entry| &entry.block) {
                setup.problem = text.clone();
                app.entries.pop();
            }
        }
        let color = |v: u32| Color::from_argb_encoded(0xff00_0000 | v);
        ui.set_setup_step(setup.settled.into());
        let computer = setup.computer.as_ref();
        let about = computer.map_or(format!("{}…", words.measuring), |computer| (words.computer)(&computer.about));
        ui.set_setup_computer(about.into());
        ui.set_setup_own((words.own)(computer.map_or(0, |computer| computer.found)).into());
        ui.set_setup_problem((&setup.problem).into());
        // Better to know it before a download of some gigabytes than after.
        let lacks = !self.demo && computer.is_some_and(|computer| !computer.runs());
        ui.set_setup_lacks(lacks);
        ui.set_setup_remark(
            if self.demo {
                words.demo
            } else if lacks {
                t().no_server
            } else {
                ""
            }
            .into(),
        );
        ui.set_offer(setup.chosen as i32);
        self.lists.offers.set(setup.shown(color(muted), color(GREEN), color(RED)));
    }

    /// How much of a model came, while one is on its way.
    fn show_coming(&mut self, ui: &Main) {
        let words = &words().first;
        let pretended =
            self.setup.as_ref().and_then(|setup| Some((setup.pretended()?, *setup.offers.get(setup.chosen)?)));
        let app = self.tabs.app();
        let coming = app.info.models.as_ref().and_then(|models| models.downloading());
        let (part, text) = match (pretended, coming, &app.coming) {
            (Some((part, model)), ..) if part >= 1.0 => (1.0, (words.ready)(model.name)),
            (Some((part, model)), ..) => (part, (words.coming)(model.name)),
            (_, Some((model, progress)), text) => {
                let text = text.clone().filter(|_| self.setup.is_none());
                (progress.percent() as f32 / 100.0, text.unwrap_or_else(|| (words.coming)(model.name)))
            }
            _ => (-1.0, String::new()),
        };
        ui.set_coming(part);
        ui.set_coming_text(text.into());
    }

    fn toggle_extra(&mut self, index: usize) {
        // The theme comes first; the others are the tab's.
        let Some(index) = index.checked_sub(1) else {
            self.set_theme(usize::from(self.theme != 1));
            return self.show();
        };
        let app = self.tabs.app();
        if let Some(extra) = app.info.extras.list(&app.info.root).into_iter().nth(index) {
            app.act(Action::Toggle(extra));
            app.picker = None;
        }
        self.show();
    }

    /// Keeps a choice of the window for the next time.
    fn keep(&mut self, name: &str, on: bool) {
        self.keep_word(name, on.then_some(""));
    }

    fn keep_word(&mut self, name: &str, word: Option<&str>) {
        let file = self.data.join(name);
        let saved = match word {
            Some(word) => fs::write(file, word),
            None if file.exists() => fs::remove_file(file),
            None => Ok(()),
        };
        if let Err(error) = saved {
            self.tabs.app().tell((t().not_saved)(&error.to_string()));
        }
    }

    fn set_theme(&mut self, theme: usize) {
        self.theme = theme.min(THEMES.len() - 1);
        let theme = self.theme();
        self.keep_word(THEME, (self.theme > 0).then_some(theme.key));
        self.small = Disc::new(432, &theme.ramp);
        self.hole = None;
        if let Some(sky) = &mut self.sky {
            sky.tint(theme.ramp);
        }
        self.paint_theme();
    }

    fn change_setting(&mut self, row: usize, option: usize) {
        let Some(knob) = self.settings.get(row).map(|set| set.knob) else { return };
        match knob {
            Knob::Model => self.tabs.app().act(Action::Models),
            Knob::Context => self.tabs.app().act(Action::Contexts),
            Knob::Thinking => {
                if let Some(level) = self.levels().get(option) {
                    self.tabs.app().act(Action::Think(*level));
                }
            }
            Knob::Voice | Knob::Knows => {
                let mut persona = Persona::load(&self.tabs.app().info.data);
                match knob {
                    Knob::Voice => persona.voice = Voice::ALL[option.min(3)],
                    _ => persona.knows = Knows::ALL[option.min(3)],
                }
                self.tabs.app().act(Action::SetPersona(persona));
            }
            Knob::Words => self.tabs.app().act(Action::Persona),
            Knob::StepLimit => {
                if (option == 1) != self.tabs.app().info.limited.load(Ordering::Relaxed) {
                    self.tabs.app().act(Action::StepLimit);
                }
            }
            Knob::Internet => {
                if (option == 1) != self.tabs.app().info.internet.load(Ordering::Relaxed) {
                    self.tabs.app().act(Action::Internet);
                }
            }
            Knob::Colors => self.set_theme(option),
            Knob::Opening => {
                if let Some((way, key)) = Entrance::ALL.get(option) {
                    self.entrance = *way;
                    self.keep_word(OPENING, (!key.is_empty()).then_some(key));
                }
            }
            Knob::Motion => {
                self.still = option == 0;
                self.keep(STILL, self.still);
            }
            Knob::Details => {
                self.details = option == 1;
                self.keep(DETAILS, self.details);
            }
            Knob::FirstUse => self.first_use(),
            Knob::Notices => {
                self.quiet = option == 0;
                self.keep(QUIET, self.quiet);
            }
            Knob::Language => {
                if let Some(language) = Language::ALL.get(option) {
                    self.tabs.app().act(Action::Speak(*language));
                }
            }
        }
        self.show();
    }

    /// How much the model can think; nothing when it cannot.
    fn levels(&mut self) -> &'static [Thinking] {
        match (self.tabs.app().info.abilities)() {
            Some(abilities) if !abilities.thinks() => &[],
            Some(abilities) => abilities.levels(),
            None => &Thinking::ALL,
        }
    }

    /// Remembers which conversation the menu is about, since the rows may move under it.
    fn open_menu(&mut self, row: usize) {
        let Some(Place::Chat { project, id: Some(id), pinned }) = self.places.get(row).cloned() else { return };
        self.held = Some((project, id));
        let chats = &self.side.projects[project].chats;
        let title = chats.iter().find(|chat| chat.id == Some(id)).map(|chat| chat.title.clone()).unwrap_or_default();
        let ui = self.ui();
        ui.set_menu_title(title.into());
        ui.set_menu_pinned(pinned);
    }

    fn pin_held(&mut self) {
        if let Some((project, id)) = self.held
            && let Err(error) = self.side.toggle_pin(project, id)
        {
            self.tabs.app().tell((t().not_saved)(&error.to_string()));
        }
        self.show();
    }

    /// Changes the saved conversation of the menu, and whoever shows it.
    fn change_held(&mut self, change: impl FnOnce(&Store, u64) -> std::io::Result<()>) {
        let Some((project, id)) = self.held.take() else { return };
        let path = self.side.projects[project].path.clone();
        let busy = |app: &App| app.root() == path && app.conversation() == Some(id) && app.busy();
        if self.tabs.apps().any(busy) {
            return self.tabs.app().tell(t().wait_or_stop);
        }
        let done = Workspace::new(&path)
            .map_err(|error| error.to_string())
            .and_then(|space| change(&Store::open(&self.data, &space), id).map_err(|error| error.to_string()));
        if let Err(error) = done {
            self.tabs.app().tell((t().not_saved)(&error));
        }
        self.side.read(project);
        for app in self.tabs.apps_mut().filter(|app| app.root() == path) {
            app.read_sessions();
        }
        self.show();
    }

    fn rename_held(&mut self, title: &str) {
        let title = title.trim();
        if !title.is_empty() {
            self.change_held(|store, id| store.rename(id, title));
        }
    }

    fn delete_held(&mut self) {
        if let Some((project, id)) = self.held
            && self.side.is_pinned(project, Some(id))
        {
            self.pin_held();
        }
        self.change_held(|store, id| store.delete(id));
    }

    /// Opens the window of the system that picks a folder.
    fn choose_folder(&mut self, purpose: Folder) {
        if self.picking.is_some() {
            return;
        }
        let title = match purpose {
            Folder::Project => words().open_folder,
            Folder::Models => t().find_model_folder,
        };
        let start = self.tabs.app().root().parent().map(Path::to_path_buf).unwrap_or_default();
        let (sender, picked) = mpsc::channel();
        self.picking = Some(picked);
        thread::spawn(move || {
            let since = Instant::now();
            let folder = rfd::FileDialog::new().set_title(title).set_directory(start).pick_folder();
            let _ = sender.send((purpose, folder, since.elapsed()));
        });
    }

    fn folder_chosen(&mut self) {
        let Some((purpose, folder, took)) = self.picking.as_ref().and_then(|picked| picked.try_recv().ok()) else {
            return;
        };
        self.picking = None;
        let action = match (purpose, folder) {
            (Folder::Project, Some(path)) => {
                self.page = Page::Talk;
                self.setup = None;
                Action::OpenTab(path)
            }
            (Folder::Models, Some(path)) => Action::ModelFolder(path),
            // The person can still write the path.
            (Folder::Project, None) if took < GAVE_UP => Action::Projects,
            (Folder::Models, None) if took < GAVE_UP => Action::FindModelFolder,
            _ => return,
        };
        self.act(action);
    }

    /// Tells whoever is in another window that something ended or waits for them.
    fn notify(&mut self) {
        let after: Vec<_> =
            self.tabs.apps().map(|app| (app.root().to_path_buf(), app.busy(), app.question.is_some())).collect();
        if after == self.before {
            return;
        }
        let before = std::mem::replace(&mut self.before, after);
        if self.active || self.quiet {
            return;
        }
        for app in self.tabs.apps() {
            let Some((_, busy, asking)) = before.iter().find(|(root, ..)| root == app.root()) else { continue };
            let title = match &app.question {
                Some(_) if !asking => words().needs_you,
                None if *busy && !app.busy() && app.work == Work::Failed => words().went_wrong,
                None if *busy && !app.busy() => words().finished,
                _ => continue,
            };
            let text = match &app.question {
                Some(question) => question_title(question),
                None => app.last_message().and_then(|text| text.lines().next()).unwrap_or_default().into(),
            };
            tell(&self.data, title(&app.info.project), text);
        }
    }

    /// Everything takes the side of the theme: the grounds, the lines and the quiet texts too.
    fn paint_theme(&mut self) {
        let ui = self.ui();
        let look = ui.global::<Look>();
        let theme = self.theme();
        let color = |v: u32| Color::from_argb_encoded(0xff00_0000 | v);
        let shift = |v: u32| color(theme.shift(v));
        look.set_accent(color(theme.accent));
        look.set_soft(color(theme.soft));
        look.set_wait(color(self.wait_color()));
        look.set_code(color(theme.code));
        look.set_on_accent(shift(0x1a0410));
        look.set_side(shift(0x0d070a));
        look.set_deep(shift(0x120a0e));
        look.set_box(shift(0x160d12));
        look.set_panel(shift(0x1a1015));
        look.set_raised(shift(0x301a24));
        look.set_ring(shift(0x3b2230));
        look.set_line(shift(0x593343));
        look.set_body(shift(0xd9c8d0));
        look.set_muted(shift(0xbda5af));
        look.set_faint(shift(0x8d7680));
        pieces::paint(theme.shift(0x8d7680), theme.code, theme.soft);
        self.show_modes();
    }

    /// Amber, or blue where amber is the color of the theme.
    fn wait_color(&self) -> u32 {
        if self.theme == 1 { 0x94cbff } else { 0xffc04a }
    }

    fn show_modes(&mut self) {
        let colors = [self.theme().accent, 0xffd9a0, 0x7be0a4, 0x6bb8ff];
        let mode = |((name, about), color): (&(&str, &str), u32)| Mode {
            name: (*name).into(),
            about: (*about).into(),
            color: Color::from_argb_encoded(0xff00_0000 | color),
            off: false,
        };
        let mut modes: Vec<Mode> = words().modes.iter().zip(colors).map(mode).collect();
        // Without a sandbox the opinion of the model runs nothing.
        modes[Level::Score as usize].off = !self.tabs.app().info.sandbox;
        self.lists.modes.set(modes);
    }

    /// Returns whether the keys meant something.
    fn shortcut(&mut self, key: &str) -> bool {
        match key.to_lowercase().as_str() {
            "k" => self.search(),
            "n" => self.new_chat(),
            "o" => self.act(Action::Sessions),
            "r" => self.act(Action::Projects),
            "t" => self.act(Action::Test),
            "p" => self.act(Action::Auto),
            "d" => {
                let ui = self.ui();
                ui.set_panel(!ui.get_panel());
            }
            _ => return false,
        }
        true
    }

    // ---------------------------------------------------------------- terminal

    /// The terminal of the open project, if the person opened it.
    fn console(&mut self) -> Option<&mut Console> {
        let root = self.tabs.app().root();
        self.consoles.iter_mut().find(|(folder, _)| folder == root).map(|(_, console)| console)
    }

    fn toggle_console(&mut self) {
        let ui = self.ui();
        let open = match self.console() {
            Some(console) => {
                console.open = !console.open;
                console.open
            }
            None => {
                let (root, window) = (self.tabs.app().root().to_path_buf(), self.ui.clone());
                let wake = move || {
                    let _ = window.upgrade_in_event_loop(|ui| ui.invoke_console_news());
                };
                // The right size comes as soon as it is on the screen.
                match Console::start(&root, 80, 12, Arc::new(wake)) {
                    Ok(console) => self.consoles.push((root, console)),
                    Err(error) => {
                        self.tabs.app().tell((words().console_failed)(&error.to_string()));
                        return self.show();
                    }
                }
                true
            }
        };
        self.show_console();
        if open {
            ui.invoke_focus_console();
        } else {
            ui.invoke_focus_box();
        }
    }

    /// Shows what changed in the terminal. Only the lines that are different are drawn again.
    fn show_console(&mut self) {
        let ui = self.ui();
        let count = self.consoles.len();
        self.consoles.retain(|(_, console)| !console.over());
        let ended = count > self.consoles.len();
        let theme = self.theme();
        let (focused, size) = (ui.get_console_focused(), (ui.get_console_columns(), ui.get_console_rows()));
        let was = ui.get_console_open();
        let Some(console) = self.console().filter(|console| console.open) else {
            if was {
                ui.set_console_open(false);
                self.console_rows.clear();
                self.lists.console.set(Vec::new());
                if ended || focused {
                    ui.invoke_focus_box();
                }
            }
            return;
        };
        if was {
            console.resize(size.0.max(2) as usize, size.1.max(1) as usize);
        }
        let rows = console.rows(theme, focused);
        let (address, selected, copied) = (console.address(), console.selected().is_some(), console.copied());
        self.console_at = Instant::now();
        let list = &self.lists.console.0;
        while list.row_count() > rows.len() {
            list.remove(list.row_count() - 1);
        }
        for (at, runs) in rows.iter().enumerate() {
            if self.console_rows.get(at) == Some(runs) && at < list.row_count() {
                continue;
            }
            let line = Line { runs: ModelRc::new(VecModel::from_iter(runs.iter().map(shown_run))) };
            if at < list.row_count() { list.set_row_data(at, line) } else { list.push(line) }
        }
        self.console_rows = rows;
        ui.set_console_title((words().console_in)(&self.tabs.app().info.project).into());
        let place = address.as_deref().and_then(|address| address.split("//").nth(1)).unwrap_or_default();
        ui.set_console_address(place.trim_end_matches('/').into());
        ui.set_console_selected(selected);
        ui.set_console_open(true);
        if let Some(text) = copied {
            ui.invoke_copy_text(text.into());
        }
    }

    fn type_in_console(&mut self, key: &str, control: bool, alt: bool, shift: bool) {
        let ui = self.ui();
        let Some(console) = self.console() else { return };
        // In a terminal, Ctrl+C alone stops the program.
        match key.to_lowercase().as_str() {
            "c" if control && shift => self.copy_from_console(),
            "v" if control && shift => console.paste(&ui.invoke_paste_text()),
            _ => console.key(key, control, alt, shift),
        }
    }

    fn copy_from_console(&mut self) {
        if let Some(text) = self.console().and_then(|console| console.selected()) {
            self.ui().invoke_copy_text(text.into());
            self.tabs.app().tell(words().copied);
            self.show();
        }
    }

    /// Puts what is selected in the message, for the person to say what to do with it.
    fn cite_console(&mut self) {
        let ui = self.ui();
        let Some(text) = self.console().and_then(|console| console.selected()) else { return };
        let draft = ui.get_draft();
        let space = if draft.trim().is_empty() { "" } else { "\n\n" };
        if self.page != Page::Talk {
            self.page = Page::Talk;
            self.show();
        }
        ui.invoke_put(format!("{draft}{space}{}\n```\n{}\n```\n", words().from_console, text.trim_end()).into());
    }

    // ---------------------------------------------------------------- time

    /// Whether the hole is there to be seen. Behind another window it stops, unless the name is on its way.
    fn animated(&self) -> bool {
        let home = self.ui().get_view() == View::Home;
        let changing = home && self.sky.as_ref().is_some_and(Sky::changing);
        (home || self.page == Page::Extras && self.setup.is_none())
            && (self.active && !self.still || changing || self.premiere.is_some())
            && !self.ui().window().is_minimized()
    }

    fn working(&self) -> bool {
        self.tabs.apps().any(App::busy)
    }

    fn wait(&self) -> Duration {
        match (self.animated(), self.modest) {
            (false, _) if self.setup.is_some() && self.active => DRIFT,
            (false, _) if self.working() => TICK,
            (false, _) => REST,
            (true, false) => SMOOTH,
            (true, true) => MODEST,
        }
    }

    fn tick(&mut self) {
        let passed = self.last.elapsed().min(Duration::from_millis(100));
        self.last = Instant::now();
        let ui = self.ui();
        let mut changed = self.tabs.receive();
        if let Some(setup) = &mut self.setup {
            changed |= setup.receive() || setup.sham.is_some();
        }
        self.notify();
        self.folder_chosen();
        if ui.window().is_minimized() {
            return;
        }
        self.tabs.app().tick();
        if !self.tabs.app().busy()
            && let Some(text) = self.next.take()
        {
            self.submit(text);
        }
        self.due |= changed;
        let working = self.working();
        let app = self.tabs.app();
        let (waited, noticed) = (self.shown_at.elapsed(), app.notice().is_some() != !ui.get_notice().is_empty());
        let running = app.ticking() && !app.busy();
        let late = waited >= LIVE && (self.due || running) || waited >= REVIEW;
        if self.due && !working || noticed || late {
            self.show();
        } else if working {
            self.show_state(&ui);
        }
        let calm = self.still || !self.active;
        if self.hole_at.elapsed() >= BREATH && working && !calm && ui.get_view() == View::Chat {
            self.turn_hole(&ui);
        }
        if self.setup.is_some() && !calm {
            self.turn += passed.as_secs_f32() / ORBIT;
            self.show_small(&ui);
        }
        // Behind another window, and with nothing to say, they stop.
        if (self.active || working) && self.turn_stars() {
            self.show_stars();
        }
        if self.tidy.is_some_and(|since| since.elapsed() >= TIDY) {
            self.tidy = None;
            give_back();
        }
        if !self.animated() {
            self.pace = SMOOTH;
            return;
        }
        self.pace = (self.pace * 31 + passed) / 32;
        // The opening is heavier than what comes after it.
        self.modest |= self.pace > MODEST && self.premiere.is_none();
        if self.premiere.is_some() {
            self.open(passed);
        } else if ui.get_view() == View::Home {
            self.animate_sky(passed, false);
        } else if self.page == Page::Extras {
            if !ui.get_holding() {
                self.turn += passed.as_secs_f32() / ORBIT;
                ui.set_turn(self.turn.fract());
            }
            self.show_small(&ui);
        }
    }

    fn show_small(&mut self, ui: &Main) {
        let time = self.turn * ORBIT / crate::sky::SPIN.as_secs_f32();
        ui.set_small_disc(Image::default());
        ui.set_small_disc(picture(&self.small, time, &mut self.hole));
    }

    /// The hole beside the message box, in the color of what Kern is doing.
    fn turn_hole(&mut self, ui: &Main) {
        self.hole_at = Instant::now();
        let time = self.born.elapsed().as_secs_f32() / crate::sky::SPIN.as_secs_f32();
        let moving = !self.still && self.hole_look.is_some_and(|(mood, _)| mood == Mood::Working);
        ui.set_hole(picture(&self.hole_disc, if moving { time } else { 0.25 }, &mut None));
    }

    fn mood(&mut self) -> Mood {
        let app = self.tabs.app();
        let failed = || work::tested(&app.entries[latest_task(app)..]) == Some(false);
        match &app.work {
            _ if app.question.is_some() => Mood::Waiting,
            Work::Busy { .. } => Mood::Working,
            Work::Failed => Mood::Failed,
            Work::Idle if failed() => Mood::Failed,
            Work::Idle => Mood::Ready,
        }
    }

    fn show_state(&mut self, ui: &Main) {
        let (mood, state) = (self.mood(), &words().state);
        let color = |v: u32| Color::from_argb_encoded(0xff00_0000 | v);
        let (wait, soft, doing) = (self.wait_color(), self.theme().soft, self.doing());
        let app = self.tabs.app();
        let (name, about, ink) = match (mood, &app.question) {
            (_, Some(question)) => (state.waiting, question_title(question), wait),
            (Mood::Working, _) => (words().work.now[work::now(app) as usize], doing, soft),
            (Mood::Failed, _) => {
                let (name, about) = if app.work == Work::Failed { state.failed } else { state.failed_test };
                (name, about.into(), RED)
            }
            _ => (state.ready.0, state.ready.1.into(), 0xffffff),
        };
        ui.set_state(name.into());
        ui.set_state_about(about.into());
        ui.set_state_color(color(ink));
        let width = (HOLE * ui.window().scale_factor()).round() as u32;
        if self.hole_disc.width != width {
            self.hole_disc = Disc::new(width, &self.theme().ramp);
            self.hole_look = None;
        }
        let look = (mood, self.theme);
        if self.hole_look != Some(look) {
            self.hole_look = Some(look);
            self.hole_disc.tint(match mood {
                Mood::Working => &self.theme().ramp,
                Mood::Waiting if self.theme == 1 => &WAITING_BLUE,
                Mood::Waiting => &WAITING,
                Mood::Ready => &READY,
                Mood::Failed => &FAILED,
            });
            self.turn_hole(ui);
        }
    }

    /// Shows the next picture of the opening. Under it, the window is ready.
    fn open(&mut self, passed: Duration) {
        let ui = self.ui();
        let theme = self.theme();
        let (Some(show), Some(sky)) = (&mut self.premiere, &mut self.sky) else { return };
        let size = ui.window().size();
        let first = show.opening.is_none();
        if first {
            sky.grown = 1.0;
            show.shrink = (size.width as f32 * size.height as f32 / PIXELS).sqrt().ceil().max(1.0) as usize;
        }
        // A window can change its size as it opens, and the name has to land in the right place.
        if first || show.size != (size.width, size.height) {
            show.size = (size.width, size.height);
            let left = ui.get_sky_x() * ui.window().scale_factor();
            let clock = show.opening.as_ref().map_or(0.0, |opening| opening.clock);
            let whole = (size.width as usize, size.height as usize);
            let mut opening = Opening::new(whole, left, sky, theme, show.shrink);
            opening.clock = clock;
            show.opening = Some(opening);
        }
        if first && self.entrance == Entrance::Loud {
            show.sound = Sound::play(&self.data);
        }
        let Some(opening) = &mut show.opening else { return };
        if !first {
            opening.step(passed);
        }
        let veil = opening.veil();
        if veil >= 1.0 {
            sky.step(passed);
        }
        if opening.over() {
            self.premiere = None;
            self.pace = SMOOTH;
            ui.set_opening(false);
            ui.set_opening_picture(Image::default());
            give_back();
            return;
        }
        let began = Instant::now();
        let (width, height) = opening.size();
        let mut pixels = SharedPixelBuffer::<Rgb8Pixel>::new(width, height);
        opening.draw(as_arrays(pixels.make_mut_bytes()), sky.time());
        ui.set_opening_picture(Image::from_rgb8(pixels));
        ui.set_opening_veil(veil);
        // The galaxy is what costs the most. A computer that cannot keep up gets a rougher one.
        if opening.clock > 1.2 {
            show.drawn += 1;
            show.spent += began.elapsed();
            if show.drawn == TRIAL && show.spent > SLOW * TRIAL && show.shrink < 4 {
                show.shrink += 1;
                show.size = (0, 0);
                (show.drawn, show.spent) = (0, Duration::ZERO);
            }
        }
        if veil < 1.0 {
            self.animate_sky(passed, true);
        }
    }

    fn skip_opening(&mut self) {
        if let Some(show) = &mut self.premiere {
            show.sound = None;
            if let Some(opening) = &mut show.opening {
                opening.skip();
            }
        }
    }

    /// The name is only drawn again when it changed, or when it has not been drawn yet.
    fn animate_sky(&mut self, passed: Duration, fresh: bool) {
        let ui = self.ui();
        let Some(sky) = &mut self.sky else { return };
        if sky.step(passed) || fresh {
            let (width, height) = sky.size();
            // The window lets go of it first, or writing to it would make a copy.
            ui.set_name(Image::default());
            let mut pixels = self
                .name
                .take()
                .filter(|pixels| (pixels.width(), pixels.height()) == (width, height))
                .unwrap_or_else(|| SharedPixelBuffer::new(width, height));
            sky.draw(as_arrays(pixels.make_mut_bytes()));
            ui.set_name(Image::from_rgb8(pixels.clone()));
            self.name = Some(pixels);
        }
        let size = sky.radius / 13.0 * WIDTH * sky.body();
        ui.set_hole_x(sky.at.0);
        ui.set_hole_y(sky.at.1);
        ui.set_hole_width(size);
        ui.set_disc(Image::default());
        ui.set_disc(picture(&sky.disc, sky.time(), &mut self.hole));
        let bits = sky.loose().map(|bit| Bit {
            x: bit.x,
            y: bit.y,
            letter: bit.letter.to_string().into(),
            color: Color::from_rgb_u8(bit.color[0], bit.color[1], bit.color[2]),
            opacity: bit.opacity,
        });
        self.lists.bits.set(bits.collect());
        if sky.swallowed()
            && let Some(text) = self.leaving.take()
        {
            self.sky = None;
            self.submit(text);
        }
    }

    /// Draws the stars again, and returns whether it did. Only the ones that say something new move.
    fn turn_stars(&mut self) -> bool {
        if self.star_at.elapsed() < STAR && self.stars.len() == self.side.projects.len() {
            return false;
        }
        self.star_at = Instant::now();
        let frame = (self.born.elapsed().as_millis() / STAR.as_millis()) as usize % STAR_TURN;
        for index in 0..self.side.projects.len() {
            let stage = self.side.projects[index].stage;
            let still = index > 5 || matches!(stage, Stage::Sun | Stage::Void);
            if !still || self.stars.get(index).is_none_or(|star| star.stage != stage) {
                let star = Star { stage, image: self.star(stage, if still { 0 } else { frame }) };
                match self.stars.get_mut(index) {
                    Some(old) => *old = star,
                    None => self.stars.push(star),
                }
            }
        }
        true
    }

    fn star(&mut self, stage: Stage, frame: usize) -> Image {
        // A little larger on a dense screen, but not so much that the pictures weigh.
        let size = (STAR_SIZE * self.ui().window().scale_factor().clamp(1.0, 1.5)) as u32;
        let film = match self.films.iter().position(|(other, _)| *other == stage) {
            Some(film) => film,
            None => {
                self.films.push((stage, vec![None; STAR_TURN]));
                self.films.len() - 1
            }
        };
        let picture = &mut self.films[film].1[frame];
        picture.get_or_insert_with(|| star_image(stage, frame as f32 / STAR_TURN as f32, size)).clone()
    }

    /// Only the stars of the side bar, which move more than the rest of it.
    fn show_stars(&self) {
        let rows = &self.lists.rows.0;
        for (at, place) in self.places.iter().enumerate() {
            if let Place::Project(index) = place
                && let (Some(star), Some(mut row)) = (self.stars.get(*index), rows.row_data(at))
                && row.star != star.image
            {
                row.star = star.image.clone();
                rows.set_row_data(at, row);
            }
        }
    }

    // ---------------------------------------------------------------- what the window shows

    fn show(&mut self) {
        let ui = self.ui();
        (self.due, self.shown_at) = (false, Instant::now());
        if self.language != Some(Language::current()) {
            self.language = Some(Language::current());
            self.speak(&ui);
        }
        self.side.update(self.tabs.apps());
        self.turn_stars();
        self.show_side(&ui);
        self.show_chat(&ui);
        self.show_panel(&ui);
        self.show_moments(&ui);
        self.show_setup(&ui);
        self.show_coming(&ui);
        self.show_box(&ui);
        self.show_picker(&ui);
        self.show_console();
        match self.page {
            Page::Talk => {}
            Page::Extras => self.show_extras(&ui),
            Page::Settings => self.show_settings(&ui),
        }
    }

    fn speak(&mut self, ui: &Main) {
        let (words, texts, say) = (words(), t(), ui.global::<Say>());
        say.set_new_chat(texts.commands[0].0.into());
        say.set_search(words.search.into());
        say.set_extras(words.extras.into());
        say.set_open_folder(words.open_folder.into());
        say.set_settings(words.settings.into());
        say.set_cite_file(words.cite_file.into());
        say.set_context(words.context.into());
        say.set_free_space(words.free_space.into());
        say.set_context_size(words.context_size.into());
        say.set_queued(words.queued.into());
        say.set_send_now(words.send_now.into());
        say.set_commit(words.commit.into());
        say.set_refuse(words.ask.no.into());
        say.set_stop(words.stop.into());
        say.set_send(words.send.into());
        say.set_copy(words.copy.into());
        say.set_made_with(words.made_with.into());
        say.set_nothing_found(texts.nothing_found.into());
        say.set_weight_about(words.weight_about.into());
        say.set_no_extras(words.no_extras.into());
        say.set_how_to_add(words.how_to_add.into());
        say.set_pin(words.pin.into());
        say.set_unpin(words.unpin.into());
        say.set_options(words.options.into());
        say.set_rename(words.rename.into());
        say.set_delete(words.delete.into());
        say.set_delete_about(words.delete_about.into());
        say.set_refuse_part(words.refuse_part.into());
        say.set_refused_part(words.refused_part.into());
        say.set_cancel(words.cancel.into());
        say.set_save(words.save.into());
        say.set_go_back(words.go_back.into());
        say.set_console(words.console.into());
        say.set_console_hide(words.console_hide.into());
        say.set_console_end(words.console_end.into());
        say.set_console_cite(words.console_cite.into());
        say.set_console_browse(words.console_browse.into());
        let (ask, end, moments, first) = (&words.ask, &words.end, &words.moments, &words.first);
        say.set_different(ask.different.into());
        say.set_see_code(ask.see_code.into());
        say.set_test_it(ask.test_it.into());
        say.set_changes_title(end.changes.into());
        say.set_see_page(end.see_page.into());
        say.set_take_back(end.undo.into());
        say.set_moments(moments.title.into());
        say.set_moments_about(moments.about.into());
        say.set_back_here(moments.back.into());
        say.set_back_about(moments.back_about.into());
        say.set_back_talk_about(moments.back_talk_about.into());
        say.set_only_files(moments.files.into());
        say.set_only_talk(moments.talk.into());
        say.set_setup_title(first.title.into());
        say.set_setup_about(first.about.into());
        say.set_download(first.download.into());
        say.set_skip(first.skip.into());
        say.set_where_title(first.where_title.into());
        say.set_where_about(first.where_about.into());
        let starts = [first.open, first.new, first.example].map(|(name, about)| [name, about].map(SharedString::from));
        ui.set_starts(Rc::new(VecModel::from(starts.concat())).into());
        self.show_modes();
        self.lists.ideas.set(self.ideas().map(SharedString::from).into());
    }

    fn show_side(&mut self, ui: &Main) {
        let words: &Words = words();
        let app = self.tabs.app();
        let (root, home) = (app.root().to_path_buf(), app.at_home() || self.page != Page::Talk);
        let (current, waiting) = (app.conversation(), app.question.is_some());
        let waits: Vec<PathBuf> =
            self.tabs.apps().filter(|app| app.question.is_some()).map(|app| app.root().to_path_buf()).collect();
        let (mut rows, mut places) = (Vec::new(), Vec::new());
        let title = |text: &str| Row { kind: RowKind::Title, text: text.into(), ..Row::default() };
        let mut pinned = self.side.pinned().peekable();
        if pinned.peek().is_some() {
            rows.push(title(words.pinned));
            places.push(Place::Title);
        }
        for (project, chat) in pinned {
            rows.push(Row {
                kind: RowKind::Chat,
                text: (&chat.title).into(),
                pinned: true,
                saved: true,
                ..Row::default()
            });
            places.push(Place::Chat { project, id: chat.id, pinned: true });
        }
        rows.push(title(words.projects));
        places.push(Place::Title);
        for (index, project) in self.side.projects.iter().enumerate() {
            let here = project.path == root;
            let git = self.tabs.apps().find(|app| app.root() == project.path).and_then(|app| app.git.as_ref());
            let note = match git {
                Some(state) if project.stage != Stage::Sun && project.stage != Stage::Void => {
                    facts(state.as_ref()).remove(0).0
                }
                _ => String::new(),
            };
            rows.push(Row {
                kind: RowKind::Project,
                text: (&project.name).into(),
                note: note.into(),
                star: self.stars.get(index).map(|star| star.image.clone()).unwrap_or_default(),
                dot: !project.open && waits.contains(&project.path),
                ..Row::default()
            });
            places.push(Place::Project(index));
            if !project.open {
                continue;
            }
            // A pinned one is already above.
            for chat in project.chats.iter().filter(|chat| !self.side.is_pinned(index, chat.id)) {
                let this = here && !home && chat.id == current.filter(|_| chat.id.is_some());
                rows.push(Row {
                    kind: RowKind::Chat,
                    text: (&chat.title).into(),
                    here: this,
                    saved: chat.id.is_some(),
                    dot: this && waiting || !here && waits.contains(&project.path) && chat.id.is_none(),
                    ..Row::default()
                });
                places.push(Place::Chat { project: index, id: chat.id, pinned: false });
            }
            if project.chats.is_empty() {
                rows.push(Row {
                    kind: RowKind::Title,
                    text: format!("        {}", words.no_chats).into(),
                    ..Row::default()
                });
                places.push(Place::Empty);
            }
        }
        self.places = places;
        self.lists.rows.set(rows);
        self.show_model(ui);
    }

    fn show_model(&mut self, ui: &Main) {
        let app = self.tabs.app();
        let known = self.extras_on.filter(|(_, at)| self.page != Page::Extras && at.elapsed() < REVIEW * 5);
        let on = known.map_or_else(
            || app.info.extras.list(&app.info.root).iter().filter(|extra| app.info.extras.is_on(extra)).count(),
            |(on, _)| on,
        );
        if known.is_none() {
            self.extras_on = Some((on, Instant::now()));
        }
        ui.set_extras_on((words().on)(on + usize::from(self.theme == 1)).into());
        let missing = app.info.models.as_ref().is_some_and(|models| models.missing());
        ui.set_model(if missing { t().choose_first.into() } else { (app.info.about)().0.into() });
        let Some(models) = app.info.models.clone() else { return };
        let Some(options) = models.options() else {
            self.weight = None;
            ui.set_memory("".into());
            return ui.set_memory_used(0.0);
        };
        let key = (options.model.clone(), Some(options.context));
        if self.weight.as_ref().is_none_or(|weight| weight.key != key) {
            let machine = models.machine();
            let total = machine.card.as_ref().map_or(machine.ram, |card| card.memory);
            let needed = ModelFile::read(&options.model)
                .map_or(0, |model| Machine::needed(model.size, model.cache, options.context));
            let text = format!("{} / {}", models::file_size(needed), models::file_size(total));
            self.weight = Some(Weight { key, text: text.into(), used: needed as f32 / total.max(1) as f32 });
        }
        if let Some(weight) = &self.weight {
            ui.set_memory(weight.text.clone());
            ui.set_memory_used(weight.used);
        }
    }

    fn show_chat(&mut self, ui: &Main) {
        let elsewhere = self.page != Page::Talk;
        let app = self.tabs.app();
        let view = match self.page {
            _ if self.setup.is_some() => View::Setup,
            Page::Extras => View::Extras,
            Page::Settings => View::Settings,
            Page::Talk if app.at_home() => View::Home,
            Page::Talk => View::Chat,
        };
        if ui.get_view() != view {
            self.tidy = Some(Instant::now());
            (self.name, self.hole) = (None, None);
            ui.set_name(Image::default());
            ui.set_disc(Image::default());
            ui.set_small_disc(Image::default());
        }
        ui.set_view(view);
        ui.set_notice(app.notice().unwrap_or_default().into());
        ui.set_question((words().question)(&app.info.project).into());
        let first = app.entries.iter().find_map(|entry| match &entry.block {
            Block::User(text) => text.lines().next(),
            _ => None,
        });
        ui.set_heading(if elsewhere { "" } else { first.unwrap_or_default() }.into());
        let mut place = app.info.project.clone();
        if let Some(state) = &app.git {
            let said: Vec<String> = facts(state.as_ref()).into_iter().map(|(text, _)| text).collect();
            if let Some(state) = state {
                place += &format!(", {}", state.branch);
            }
            place += &format!(", {}", said.join(", "));
        }
        ui.set_place(if elsewhere { String::new() } else { place }.into());

        self.show_pieces();
        self.show_state(ui);
        ui.set_ending(self.ending());
    }

    /// What the latest task left, once it ended.
    fn ending(&mut self) -> Ending {
        let served = self.console().and_then(|console| console.address()).is_some();
        let page = served || self.page_file().is_some();
        let undone = self.undone;
        let app = self.tabs.app();
        let entries = &app.entries[latest_task(app).min(app.entries.len())..];
        let (created, changed) = work::files(entries);
        // When it could not be taken back, Kern says why and the changes are still there.
        let failed = matches!(app.entries.last().map(|entry| &entry.block), Some(Block::Error(_)));
        if app.busy() || app.question.is_some() || created.len() + changed.len() == 0 || undone && !failed {
            return Ending::default();
        }
        let (said, end) = (&words().work, &words().end);
        let mut parts = Vec::new();
        parts.extend((!created.is_empty()).then(|| (said.created)(created.len())));
        parts.extend((!changed.is_empty()).then(|| (said.changed)(changed.len())));
        let (how, proof) = match work::tested(entries) {
            None => (0, end.untested),
            Some(true) => (1, end.passed),
            Some(false) => (2, end.failed),
        };
        Ending { title: work::sentence(&parts).into(), proof: proof.into(), how, page, test: how == 0 }
    }

    /// The page that the latest task made or changed, for the browser.
    fn page_file(&mut self) -> Option<PathBuf> {
        let app = self.tabs.app();
        let (created, changed) = work::files(&app.entries[latest_task(app).min(app.entries.len())..]);
        let files: Vec<&str> = created.into_iter().chain(changed).collect();
        let ends = |file: &&str, all: &[&str]| all.iter().any(|end| file.ends_with(end));
        let index = || files.iter().any(|file| ends(file, &[".css", ".js"])).then_some("index.html");
        let page = files.iter().copied().find(|file| ends(file, &[".html", ".htm"])).or_else(index)?;
        Some(app.root().join(page)).filter(|path| path.is_file())
    }

    fn see_page(&mut self) {
        let address = self.console().and_then(|console| console.address());
        let file = || self.page_file().map(|path| path.display().to_string());
        if let Some(place) = address.or_else(file) {
            browse(&place);
        }
    }

    /// Draws the conversation from the first entry that changed. The rest of a long one costs nothing.
    fn show_pieces(&mut self) {
        let look = (self.theme, Language::current() as usize, self.details);
        let details = self.details;
        let folds = self.fold();
        let app = self.tabs.app();
        // Only the last answer to each message can be copied whole, once it is complete.
        let mut ends = !app.busy();
        let mut looks: Vec<(u64, bool)> = Vec::with_capacity(app.entries.len());
        for (entry, fold) in app.entries.iter().zip(&folds).rev() {
            looks.push((pieces::mark(entry, (look, ends, fold)), ends));
            ends = match entry.block {
                Block::User(_) => true,
                Block::Answer(_) => false,
                _ => ends,
            };
        }
        looks.reverse();
        let mut same = self.marks.iter().zip(&looks).take_while(|(old, new)| old.0 == new.0).count();
        loop {
            self.marks.truncate(same);
            let before: usize = self.marks.iter().map(|(_, count)| count).sum();
            self.owners.truncate(before.saturating_sub(self.cut));
            let mut drawn = Vec::new();
            for (index, (mark, ends)) in looks.iter().enumerate().skip(same) {
                let mut pieces = pieces::of(&app.entries[index], &folds[index], details);
                if !ends {
                    pieces.iter_mut().for_each(|piece| piece.end = false);
                }
                self.marks.push((*mark, pieces.len()));
                self.owners.extend(std::iter::repeat_n(index, pieces.len()));
                drawn.extend(pieces);
            }
            let total = before + drawn.len();
            let cut = total.saturating_sub(PIECES).div_ceil(GROUP) * GROUP;
            if same == 0 {
                self.cut = cut;
                self.owners.drain(..cut);
                return self.lists.pieces.set(drawn.split_off(cut));
            }
            if cut == self.cut && before >= cut {
                return self.lists.pieces.set_from(before - cut, drawn);
            }
            same = 0;
        }
    }

    /// The work between two things that the model said folds into one line. While it goes on, it is open.
    fn fold(&mut self) -> Vec<Fold> {
        let (busy, folds) = (self.tabs.app().busy(), &mut self.folds);
        let app = self.tabs.app();
        let first = app.messages().next().map(|(_, text)| text.to_string()).unwrap_or_default();
        if folds.0.as_deref() != Some(app.root()) || folds.1 != first {
            *folds = (Some(app.root().into()), first, Vec::new());
        }
        let asking = app.question.is_some();
        let mut all = vec![Fold::default(); app.entries.len()];
        // The step that waits for the person is told by the question.
        if asking && let Some(last) = all.last_mut() {
            last.inside = matches!(app.entries.last().map(|entry| &entry.block), Some(Block::Step { .. }));
        }
        for group in work::groups(&app.entries, asking) {
            let going = busy && !asking && group.end == app.entries.len();
            let chosen = folds.2.iter().find(|(start, _)| *start == group.start).map(|(_, open)| *open);
            let open = chosen.unwrap_or(going);
            let title = match going {
                true => words().work.now[work::latest(&app.entries[group.clone()]) as usize].into(),
                false => work::told(&app.entries[group.clone()]),
            };
            let thought = matches!(app.entries[group.start].block, Block::Thought { .. });
            let alone = group.len() == 1 && thought;
            all[group.clone()].fill(Fold { title: None, inside: true, open, alone });
            all[group.start].title = Some(title);
        }
        all
    }

    /// What the model is doing now, for how long, and how fast it writes.
    fn doing(&mut self) -> String {
        let details = self.details;
        let app = self.tabs.app();
        match &app.work {
            Work::Busy { since, .. } if app.question.is_none() => {
                let time = clock_time(since.elapsed());
                // The tokens only interest who asked for details; how much was read, everyone who waits.
                let live = app.live(&time);
                let live = if details || live.contains('%') { live } else { time };
                format!("{}…  {live}", app.phrase())
            }
            _ => String::new(),
        }
    }

    fn show_panel(&mut self, ui: &Main) {
        let app = self.tabs.app();
        let latest = latest_change(app);
        if app.at_home() {
            (self.shown, self.changes) = (None, 0);
        }
        // A new change opens by itself, once.
        let count = latest.map_or(0, |index| index + 1);
        if count > self.changes {
            (self.shown, self.changes) = (latest, count);
        }
        // Whoever went back has fewer, and the next one is new again.
        self.changes = count;
        let asking = app.question.is_some();
        if self.shown.is_some_and(|index| index >= app.entries.len()) {
            self.shown = None;
        }

        let (mut path, mut lines, mut files) = ("", Vec::new(), Vec::new());
        if let Some(question) = &app.question {
            if self.refused.0 != Some(question.since) {
                self.refused = (Some(question.since), Vec::new());
            }
            let refused = &self.refused.1;
            let mut ask = asked(question);
            let (yes, always) = answers(question);
            let (text, note) = question_text(question);
            ui.set_panel_title(words().end.wants.into());
            ui.set_panel_text(text.into());
            ui.set_panel_note(note.into());
            ui.set_panel_risky(question.risky);
            ui.set_panel_yes(yes.into());
            ui.set_panel_always(always.into());
            ui.set_panel_change(question.explainable());
            if let Approval::Write { path: file, diff, .. } = &question.request {
                (path, lines) = (file, pieces::parts_of_diff(diff, refused, words().part));
                let parts = lines.iter().filter(|line| line.sign == "@").count();
                if !refused.is_empty() {
                    ask.yes = (words().apply_part)(parts - refused.len(), parts).into();
                    ask.always = "".into();
                    ui.set_panel_yes(ask.yes.clone());
                    ui.set_panel_always("".into());
                }
            }
            ui.set_ask(ask);
        } else {
            ui.set_ask(Ask::default());
            ui.set_panel_text("".into());
            ui.set_panel_note("".into());
            files = self.shown.map(|index| changed_files(app, index)).unwrap_or_default();
            ui.set_panel_title(words().end.changed.into());
        }
        // The entry that was opened may not be the latest of its file.
        let target = self.shown.and_then(|index| app.entries.get(index)).map(|entry| &entry.block);
        let target = if let Some(Block::Step { target, .. }) = target { target.as_str() } else { "" };
        let of_latest_task = latest.is_some_and(|latest| files.iter().any(|(index, ..)| *index == latest));
        let mut counts = [0, 0];
        let list = files.iter().map(|(_, path, lines)| {
            let [added, removed] = sized(lines);
            Changed { path: (*path).into(), added, removed, shown: *path == target }
        });
        self.lists.files.set(list.collect());
        let all = files.iter().flat_map(|(_, _, lines)| lines).chain(&lines);
        all.for_each(|line| match line.sign.as_str() {
            "+" => counts[0] += 1,
            "-" => counts[1] += 1,
            _ => {}
        });
        ui.set_changes_added(format!("+{}", counts[0]).into());
        ui.set_changes_removed(if counts[1] > 0 { format!("−{}", counts[1]) } else { String::new() }.into());
        if let Some((_, file, all)) = files.into_iter().find(|(_, path, _)| *path == target) {
            (path, lines) = (file, all);
        }
        ui.set_panel_asking(asking);
        ui.set_panel_undo(!app.busy() && of_latest_task && !self.undone);
        ui.set_has_panel(!path.is_empty());
        let [added, removed] = sized(&lines);
        ui.set_panel_added(added);
        ui.set_panel_removed(removed);
        ui.set_panel_path(path.into());
        // Coloring the code costs more than all of the rest, so it waits for something new.
        let mut code = DefaultHasher::new();
        (path, self.theme).hash(&mut code);
        lines.iter().for_each(|line| (line.code.as_str(), line.sign.as_str(), line.refused).hash(&mut code));
        let code = code.finish();
        if code != self.code {
            self.code = code;
            pieces::color_code(&mut lines, path);
            self.lists.lines.set(lines);
        }
    }

    /// Each message is a point where the conversation, the files or both can go back to.
    fn show_moments(&mut self, ui: &Main) {
        if !(ui.get_panel() && ui.get_at_moments()) || self.page != Page::Talk {
            return;
        }
        let said = &words().moments;
        let app = self.tabs.app();
        let starts: Vec<usize> = app.messages().map(|(index, _)| index).collect();
        let key = (app.entries.len(), starts.len());
        if !app.busy() && (self.later.0 != key || self.later.1.len() != starts.len()) {
            let later = (0..starts.len()).map(|message| app.changed_from(message).is_ok_and(|files| !files.is_empty()));
            self.later = (key, later.collect());
        }
        let first =
            Moment { title: said.start.into(), files: self.later.1.first() == Some(&true), ..Moment::default() };
        let mut moments = vec![first];
        for (message, (index, text)) in app.messages().enumerate() {
            let end = starts.get(message + 1).copied().unwrap_or(app.entries.len());
            let (created, changed) = work::files(&app.entries[index..end]);
            let now = message + 1 == starts.len();
            let time = app.asked_at(message);
            let mut about = Vec::new();
            about.extend((now || time > 0).then(|| if now { said.now.to_string() } else { age(time) }));
            about.extend((!created.is_empty()).then(|| (words().work.created)(created.len())));
            about.extend((!changed.is_empty()).then(|| (words().work.changed)(changed.len())));
            moments.push(Moment {
                title: text.lines().next().unwrap_or_default().into(),
                about: about.join(", ").into(),
                now,
                files: self.later.1.get(message + 1) == Some(&true),
            });
        }
        self.lists.moments.set(moments);
    }

    /// Goes back to right after a moment of the list, which is right before the message with its number.
    fn back(&mut self, message: usize, talk: bool, files: bool) {
        self.undone = files && !talk;
        self.later = Default::default();
        self.act(Action::Back { message, talk, files });
    }

    fn show_box(&mut self, ui: &Main) {
        let app = self.tabs.app();
        // Kern gives back what could not be sent, and the names of the files that were picked.
        if !app.editor.is_empty() {
            let text = app.editor.text().to_string();
            app.editor.clear();
            let draft = ui.get_draft();
            let space = if draft.is_empty() || draft.ends_with(char::is_whitespace) { "" } else { " " };
            ui.invoke_put(format!("{draft}{space}{text}").into());
        }
        let state = &words().state;
        let hint = match &app.question {
            Some(question) if question.explaining => t().what_should_change,
            Some(question) if question.explainable() => state.hint_waiting,
            _ if app.busy() => state.hint_busy,
            _ if app.at_home() => state.hint_home,
            _ => state.hint,
        };
        ui.set_hint(hint.into());
        ui.set_busy(app.busy());
        ui.set_queued(app.queued.as_deref().unwrap_or_default().replace('\n', " ").into());
        ui.set_mode(if app.planning { 3 } else { app.level() as i32 });
        match app.context {
            Some((used, size)) if size > 0 => {
                let part = used as f32 / size as f32;
                ui.set_context(format!("{:.0}%", part * 100.0).into());
                ui.set_context_used(part);
                ui.set_context_about((words().context_of)(&thousands(used), &thousands(size)).into());
            }
            _ => ui.set_context("".into()),
        }
    }

    fn show_picker(&mut self, ui: &Main) {
        let app = self.tabs.app();
        let Some(picker) = &app.picker else {
            if ui.get_picking() {
                ui.set_picking(false);
                ui.invoke_focus_box();
            }
            return;
        };
        let found = picker.found();
        let commands = picker.kind == Kind::Commands;
        ui.set_pick_hint(if commands { words().find_all } else { picker.title() }.into());
        let computer = app.info.models.as_ref().filter(|_| picker.kind == Kind::Models);
        ui.set_pick_top(computer.map(|models| models::computer(models.machine())).unwrap_or_default().into());
        let sides = picker.sides();
        let side = sides.map_or(0, |sides| sides.iter().position(|(kind, _)| *kind == picker.kind).unwrap_or_default());
        ui.set_side(side as i32);
        self.lists.sides.set(sides.iter().flatten().map(|(_, name)| (*name).into()).collect());
        if ui.get_query() != picker.query.text() {
            ui.set_query(picker.query.text().into());
        }
        let row = |item: &&Item| Choice {
            label: (&item.label).into(),
            detail: item.detail.split_whitespace().collect::<Vec<_>>().join(" ").into(),
        };
        self.lists.choices.set(found.iter().map(row).collect());
        ui.set_chosen(picker.selected.min(found.len().saturating_sub(1)) as i32);
        ui.set_picking(true);
    }

    fn show_settings(&mut self, ui: &Main) {
        let (words, texts) = (words(), t());
        let set = &words.set;
        let (levels, thinking) = (self.levels(), self.tabs.app().info.thinking.get());
        let line = |knob, group, name, about: String, options: Vec<&'static str>, chosen| Set {
            knob,
            group,
            name,
            about,
            options,
            dots: false,
            chosen,
        };
        let mut all = Vec::new();
        let app = self.tabs.app();
        if let Some(models) = &app.info.models {
            let name = if models.missing() { texts.choose_first.into() } else { (app.info.about)().0 };
            let needs = self.weight.as_ref().map(|weight| format!(" · {}", weight.text)).unwrap_or_default();
            all.push(line(Knob::Model, set.model, set.model, name + &needs, vec![set.change], None));
            if let Some(options) = models.options() {
                let size = (set.context_about)(&thousands(options.context));
                all.push(line(Knob::Context, "", set.context, size, vec![set.change], None));
            }
        }
        // A model that always thinks does it as little as it can.
        if let Some(first) = levels.first() {
            let thinking = if levels.contains(&thinking) { thinking } else { *first };
            let names = levels.iter().map(|level| texts.thinking_levels[*level as usize].0).collect();
            let group = if all.is_empty() { set.model } else { "" };
            let about = texts.thinking_levels[thinking as usize].1.into();
            let chosen = levels.iter().position(|level| *level == thinking);
            all.push(line(Knob::Thinking, group, set.thinking, about, names, chosen));
        }
        let persona = Persona::load(&self.tabs.app().info.data);
        let at = Voice::ALL.iter().position(|voice| *voice == persona.voice);
        let (name, about) = set.voice;
        all.push(line(Knob::Voice, set.person, name, about.into(), texts.persona.voices.to_vec(), at));
        let at = Knows::ALL.iter().position(|knows| *knows == persona.knows);
        let (name, about) = set.knows;
        all.push(line(Knob::Knows, "", name, about.into(), texts.persona.levels.to_vec(), at));
        let (name, about) = set.words;
        let about = if persona.words.is_empty() { about.into() } else { persona.words };
        all.push(line(Knob::Words, "", name, about, vec![set.change], None));
        let limited = usize::from(self.tabs.app().info.limited.load(Ordering::Relaxed));
        let (name, about) = set.step_limit;
        all.push(line(Knob::StepLimit, "", name, about.into(), set.off_on.to_vec(), Some(limited)));
        let internet = usize::from(self.tabs.app().info.internet.load(Ordering::Relaxed));
        let (name, about) = set.internet;
        all.push(line(Knob::Internet, "", name, about.into(), set.off_on.to_vec(), Some(internet)));
        let (colors, off_on) = (set.color_names.to_vec(), set.off_on.to_vec());
        let name = colors[self.theme].to_string();
        let theme = line(Knob::Colors, set.looks, set.colors, name, colors, Some(self.theme));
        all.push(Set { dots: true, ..theme });
        let ways = set.opening_ways.to_vec();
        let about = set.opening_about.into();
        all.push(line(Knob::Opening, "", set.opening, about, ways, Some(self.entrance as usize)));
        let moves = Some((!self.still).into());
        all.push(line(Knob::Motion, "", set.motion, set.motion_about.into(), off_on.clone(), moves));
        let (name, about) = set.details;
        let shown = Some(self.details.into());
        all.push(line(Knob::Details, "", name, about.into(), off_on.clone(), shown));
        let tells = Some((!self.quiet).into());
        all.push(line(Knob::Notices, set.general, set.notices, set.notices_about.into(), off_on, tells));
        let languages = Language::ALL.map(|language| language.name()).to_vec();
        let current = Language::ALL.iter().position(|language| *language == Language::current());
        all.push(line(Knob::Language, "", set.language, String::new(), languages, current));
        let (name, about) = words.first.again;
        all.push(line(Knob::FirstUse, "", name, about.into(), vec![words.see], None));
        if all == self.settings && self.lists.settings.0.row_count() > 0 {
            return;
        }
        let dot = |color: u32| Color::from_argb_encoded(0xff00_0000 | color);
        let row = |set: &Set| Setting {
            group: set.group.into(),
            name: set.name.into(),
            about: (&set.about).into(),
            options: Rc::new(VecModel::from_iter(set.options.iter().map(|text| SharedString::from(*text)))).into(),
            colors: match set.dots {
                true => Rc::new(VecModel::from_iter(THEMES.iter().map(|theme| dot(theme.accent)))).into(),
                false => ModelRc::default(),
            },
            chosen: set.chosen.map_or(-1, |chosen| chosen as i32),
        };
        self.lists.settings.set(all.iter().map(row).collect());
        self.settings = all;
        let file = config::file().map(|path| projects::shown(&path)).unwrap_or_default();
        ui.set_about_kern((set.about)(env!("CARGO_PKG_VERSION"), &file).into());
    }

    fn show_extras(&mut self, ui: &Main) {
        let (words, texts) = (words(), t());
        let app = self.tabs.app();
        let (name, kind, about) = words.theme;
        let mut list = vec![Extra {
            name: name.into(),
            kind: kind.into(),
            about: about.into(),
            weight: words.weightless.into(),
            size: 12.0,
            on: self.theme == 1,
        }];
        let mut total = 0;
        for extra in app.info.extras.list(&app.info.root) {
            let on = app.info.extras.is_on(&extra);
            let (name, kind, about, tokens) = match &extra {
                Addition::Skill { name, description, .. } => {
                    let tokens = estimate_tokens(&[Message::user(format!("{name}: {description}"))], &[]);
                    (name, "Skill".to_string(), description.clone(), Some(tokens))
                }
                Addition::Web => (&t().web_name.into(), "Web".into(), t().web_about.into(), None),
                Addition::Server { name, tools: 0 } => (name, "MCP".into(), String::new(), None),
                Addition::Server { name, tools } => (name, "MCP".into(), (texts.tools)(*tools), None),
            };
            total += tokens.filter(|_| on).unwrap_or(0);
            list.push(Extra {
                name: name.into(),
                kind: kind.into(),
                about: about.into(),
                weight: tokens.map(words.weight).unwrap_or_default().into(),
                size: 12.0 + (tokens.unwrap_or(60) as f32).sqrt() * 1.2,
                on,
            });
        }
        self.lists.extras.set(list);
        ui.set_extras_weight((words.weight)(total).into());
    }
}

fn shown_run(run: &console::Run) -> Run {
    let color = |color: u32| Color::from_argb_encoded(0xff00_0000 | color);
    Run {
        at: run.at as i32,
        length: run.length as i32,
        text: (&run.text).into(),
        ink: color(run.ink),
        back: run.back.map(color).unwrap_or_default(),
        bold: run.bold,
        italic: run.italic,
        underlined: run.underlined,
    }
}

fn as_arrays<const N: usize>(bytes: &mut [u8]) -> &mut [[u8; N]] {
    bytes.as_chunks_mut().0
}

/// Draws over the last picture, whose hole and disc were in the same places.
fn picture(disc: &Disc, time: f32, last: &mut Option<SharedPixelBuffer<Rgba8Pixel>>) -> Image {
    let mut pixels = last
        .take()
        .filter(|pixels| (pixels.width(), pixels.height()) == (disc.width, disc.height))
        .unwrap_or_else(|| SharedPixelBuffer::new(disc.width, disc.height));
    disc.paint(as_arrays(pixels.make_mut_bytes()), time);
    *last = Some(pixels.clone());
    Image::from_rgba8(pixels)
}

fn star_image(stage: Stage, time: f32, size: u32) -> Image {
    let ramp = stage.colors();
    let mut pixels = SharedPixelBuffer::<Rgba8Pixel>::new(size, size);
    for (at, pixel) in as_arrays(pixels.make_mut_bytes()).iter_mut().enumerate() {
        let place = |n: usize| ((n as f32 + 0.5) / size as f32 - 0.5) * 13.0;
        let side = size as usize;
        let light = glow(stage, place(at % side), place(at / side), time);
        let [r, g, b] = mix(&ramp, light);
        *pixel = [r, g, b, (light * 900.0).clamp(0.0, 255.0) as u8];
    }
    Image::from_rgba8(pixels)
}

/// Opens the window and stays until it closes.
pub fn run(shared: Shared, project: &Path, demo: bool) -> Result<(), String> {
    let failed = |error: slint::PlatformError| error.to_string();
    let backend = slint::BackendSelector::new().backend_name("winit".into()).renderer_name("software".into());
    backend.select().map_err(failed)?;
    let ui = Main::new().map_err(failed)?;
    let gui = Rc::new(RefCell::new(Gui::new(shared, project, demo, &ui)?));

    // Each thing the person can do, in one line.
    macro_rules! on {
        ($event:ident, |$gui:ident $(, $name:ident)*| $body:expr) => {{
            let gui = gui.clone();
            ui.$event(move |$($name),*| {
                let mut $gui = gui.borrow_mut();
                $body
            });
        }};
    }
    on!(on_new_chat, |gui| gui.new_chat());
    on!(on_search, |gui| gui.search());
    on!(on_open_extras, |gui| {
        gui.page = Page::Extras;
        gui.leaving = None;
        gui.show();
    });
    on!(on_pick_row, |gui, row| gui.pick_row(row as usize));
    on!(on_more_row, |gui, row| gui.more_row(row as usize));
    on!(on_menu_row, |gui, row| gui.open_menu(row as usize));
    on!(on_pin_row, |gui| gui.pin_held());
    on!(on_rename_row, |gui, title| gui.rename_held(&title));
    on!(on_delete_row, |gui| gui.delete_held());
    on!(on_open_settings, |gui| {
        gui.page = Page::Settings;
        gui.leaving = None;
        gui.show();
    });
    on!(on_set_setting, |gui, row, option| gui.change_setting(row as usize, option as usize));
    on!(on_open_folder, |gui| gui.choose_folder(Folder::Project));
    on!(on_open_models, |gui| gui.act(Action::Models));
    on!(on_replay, |gui| {
        gui.new_chat();
        if let Some(sky) = &mut gui.sky {
            sky.replay();
        }
    });
    on!(on_sky_size, |gui, width, height| {
        let scale = gui.ui().window().scale_factor();
        if width >= 50.0 && height >= 50.0 {
            let mut sky = Sky::new(width, height, scale, gui.theme().ramp);
            // A new size is not a new arrival.
            if let Some(old) = &gui.sky {
                sky.grown = old.grown;
            }
            gui.sky = Some(sky);
        }
    });
    on!(on_sky_pull, |gui, x, y| {
        if let Some(sky) = &mut gui.sky {
            sky.pull(x, y);
        }
    });
    on!(on_sky_release, |gui| {
        if let Some(sky) = &mut gui.sky {
            sky.release();
        }
    });
    on!(on_idea, |gui, index| {
        let text = gui.ideas()[index as usize].to_string();
        gui.submit(text);
    });
    on!(on_changes, |gui, piece| {
        let Some(index) = gui.owners.get(piece as usize).copied() else { return };
        if let Some(piece) = gui.lists.pieces.0.row_data(piece as usize).filter(|piece| piece.kind == PieceKind::Work) {
            gui.folds.2.retain(|(start, _)| *start != index);
            gui.folds.2.push((index, !piece.open));
            return gui.show();
        }
        match gui.tabs.app().entries.get_mut(index) {
            Some(entry) if !matches!(entry.block, Block::Step { .. }) => entry.open = !entry.open,
            _ => {
                gui.shown = Some(index);
                gui.ui().set_at_moments(false);
                gui.ui().set_panel(true);
            }
        }
        gui.show();
    });
    on!(on_copy, |gui, text| {
        gui.ui().invoke_copy_text(text);
        gui.tabs.app().tell(words().copied);
        gui.show();
    });
    on!(on_copy_whole, |gui, piece| {
        let Some(index) = gui.owners.get(piece as usize).copied() else { return };
        let text = match gui.tabs.app().entries.get(index).map(|entry| &entry.block) {
            Some(Block::User(text) | Block::Answer(text)) => SharedString::from(text),
            _ => return,
        };
        gui.ui().invoke_copy_text(text);
        gui.tabs.app().tell(words().copied);
        gui.show();
    });
    on!(on_go_back, |gui, piece| {
        let Some(index) = gui.owners.get(piece as usize).copied() else { return };
        if let Some(message) = gui.tabs.app().message_at(index) {
            gui.act(Action::BackTo(message));
        }
    });
    on!(on_answer, |gui, index| {
        gui.answer([Answer::Yes, Answer::Always, Answer::No, Answer::Explain][index as usize]);
    });
    on!(on_comment, |gui, line| {
        if gui.tabs.app().question.is_some() {
            gui.tabs.app().choose(Answer::Explain);
        }
        // Each line gets a comment of its own, and all of them go in the same message.
        let draft = gui.ui().get_draft();
        let draft = if draft.trim().is_empty() { String::new() } else { format!("{}\n", draft.trim_end()) };
        gui.ui().invoke_put(format!("{draft}{}", (words().at_line)(&line)).into());
    });
    on!(on_pick_file, |gui, row| {
        let files = gui.shown.map(|index| changed_files(gui.tabs.app(), index)).unwrap_or_default();
        if let Some((index, ..)) = files.get(row as usize) {
            gui.shown = Some(*index);
        }
        gui.show();
    });
    on!(on_refuse_part, |gui, part| {
        let (part, refused) = (part as usize, &mut gui.refused.1);
        match refused.iter().position(|&other| other == part) {
            Some(place) => drop(refused.remove(place)),
            None => refused.push(part),
        }
        gui.show();
    });
    on!(on_undo, |gui| {
        gui.undone = true;
        gui.act(Action::Undo);
        gui.ui().set_panel(false);
    });
    on!(on_see_page, |gui| gui.see_page());
    on!(on_test, |gui| gui.act(Action::Test));
    on!(on_back, |gui, message, talk, files| gui.back(message as usize, talk, files));
    on!(on_look_back, |gui| gui.show());
    on!(on_choose_offer, |gui, offer| {
        if let Some(setup) = &mut gui.setup {
            setup.chosen = offer as usize;
        }
        gui.show();
    });
    on!(on_get_offer, |gui| gui.get_offer());
    on!(on_use_own, |gui| gui.use_own());
    ui.on_get_server(|| browse("https://github.com/ggml-org/llama.cpp/releases"));
    on!(on_skip_setup, |gui| gui.new_chat());
    on!(on_begin, |gui, way| gui.start(way));
    on!(on_commit, |gui| gui.submit(words().commit_request.into()));
    on!(on_send, |gui| gui.send());
    on!(on_stop, |gui| {
        gui.tabs.app().stop();
        gui.show();
    });
    on!(on_cite, |gui| gui.act(Action::Files));
    on!(on_set_mode, |gui, mode| gui.set_mode(mode as usize));
    on!(on_send_now, |gui| gui.send_now());
    on!(on_drop_queued, |gui| {
        gui.tabs.app().queued = None;
        gui.show();
    });
    on!(on_free, |gui| gui.act(Action::Compact));
    on!(on_context_size, |gui| gui.act(Action::Contexts));
    on!(on_typed, |gui, text| gui.typed(&text));
    on!(on_pick, |gui, index| gui.pick(index as usize));
    on!(on_pick_step, |gui, by| {
        if let Some(picker) = &mut gui.tabs.app().picker {
            picker.step(by as isize);
        }
        gui.show();
    });
    on!(on_next_side, |gui| {
        gui.tabs.app().next_side();
        gui.show();
    });
    on!(on_pick_complete, |gui| {
        let app = gui.tabs.app();
        if let Some(picker) = &mut app.picker {
            picker.complete();
            app.suggest();
        }
        gui.show();
    });
    on!(on_pick_close, |gui| {
        gui.tabs.app().picker = None;
        gui.show();
    });
    on!(on_toggle_extra, |gui, index| gui.toggle_extra(index as usize));
    on!(on_add_extra, |gui| {
        gui.page = Page::Talk;
        gui.act(Action::HowToAddExtras);
    });
    on!(on_toggle_console, |gui| gui.toggle_console());
    on!(on_console_typed, |gui, key, control, alt, shift| gui.type_in_console(&key, control, alt, shift));
    on!(on_console_mouse, |gui, what, column, row, right, shift| {
        let what = [Mouse::Press, Mouse::Move, Mouse::Release, Mouse::Twice][what as usize];
        if let Some(console) = gui.console() {
            console.mouse(what, column as usize, row as usize, right, shift);
        }
        gui.show_console();
    });
    on!(on_console_scrolled, |gui, lines, column, row| {
        if let Some(console) = gui.console() {
            console.scroll(lines * 3, column as usize, row as usize);
        }
        gui.show_console();
    });
    on!(on_console_browse, |gui| {
        if let Some(address) = gui.console().and_then(|console| console.address()) {
            browse(&address);
        }
    });
    on!(on_console_cite, |gui| gui.cite_console());
    on!(on_console_end, |gui| {
        let root = gui.tabs.app().root().to_path_buf();
        gui.consoles.retain(|(folder, _)| *folder != root);
        gui.show_console();
    });
    let console = gui.clone();
    ui.on_console_news(move || {
        // It also comes when the size changes, which may be in the middle of something else.
        let Ok(mut gui) = console.try_borrow_mut() else { return };
        let passed = gui.console_at.elapsed();
        if passed >= CONSOLE {
            gui.show_console();
        } else if !gui.console_due {
            gui.console_due = true;
            let later = console.clone();
            Timer::single_shot(CONSOLE - passed, move || {
                let mut gui = later.borrow_mut();
                gui.console_due = false;
                gui.show_console();
            });
        }
    });
    on!(on_skip_opening, |gui| gui.skip_opening());
    on!(on_shortcut, |gui, key| gui.shortcut(&key));

    gui.borrow_mut().show();
    let watching = gui.clone();
    ui.window().on_winit_window_event(move |_, event| {
        if let WindowEvent::Focused(active) = event
            && let Ok(mut gui) = watching.try_borrow_mut()
        {
            gui.active = *active;
        }
        EventResult::Propagate
    });
    let timer = Rc::new(Timer::default());
    let ticking = gui.clone();
    let clock = Rc::downgrade(&timer);
    timer.start(TimerMode::Repeated, TICK, move || {
        let mut gui = ticking.borrow_mut();
        gui.tick();
        if let Some(clock) = clock.upgrade()
            && clock.interval() != gui.wait()
        {
            clock.set_interval(gui.wait());
        }
        if gui.tabs.app().quit {
            let _ = slint::quit_event_loop();
        }
    });
    ui.show().map_err(failed)?;
    ui.invoke_focus_box();
    slint::run_event_loop().map_err(failed)?;
    drop(timer);
    drop(ui);
    // Waits for the tasks to stop, since one of them may own the model's process.
    if let Ok(gui) = Rc::try_unwrap(gui) {
        gui.into_inner().quit();
    }
    Ok(())
}

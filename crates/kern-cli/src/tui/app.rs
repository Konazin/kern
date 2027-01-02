//! Everything the screen knows, and what each key does. Drawing lives in `view`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use kern_core::{Answer, Error, Event, Exchange, Stop};
use kern_llm::{Abilities, Cancel, Dial, Machine, ModelFile, Place, Thinking};
use kern_tools::{
    Approval, Decision, Extra, Journal, Moment, Reach, RepositoryState, Status, Summary, UndoReport, Verification,
    Workspace, command_words, needs_person, reach,
};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position, Rect};

use super::art::Mood;
use super::editor::Editor;
use super::picker::{Item, Kind, Picker};
use super::star::{Stage, facts};
use super::text::{self, Row};
use super::worker::{self, Ended, Job, Level, News, Rules};
use crate::config::{self, data_folder};
use crate::download::Problem;
use crate::endpoints::{self, State};
use crate::explain::{describe, explain};
use crate::export;
use crate::extras::Catalog;
use crate::language::{Activity, Language, t};
use crate::models::{self, Models, Suggestion};
use crate::persona::{Knows, LONGEST, Persona, Voice};
use crate::projects;
use crate::saved;
use crate::sessions::{Session, Store, age, now};

/// Longer changes start closed, so they do not push the conversation away.
const SHORT_DIFF: usize = 14;
/// Lines that one turn of the wheel moves.
const WHEEL: usize = 3;
/// Keys typed just before a question appears were meant for the message box.
pub const TYPING: Duration = Duration::from_millis(600);
/// How long a letter that answers a question waits, because it may be the first one of a message.
const DECIDED: Duration = Duration::from_millis(400);
/// After Ctrl+C stops something, a second one this soon still means the same.
const INSISTING: Duration = Duration::from_secs(1);
/// Clicks this close in time count as a double click.
const DOUBLE: Duration = Duration::from_millis(400);
/// How long each phrase stays while the model works.
const PHRASE: Duration = Duration::from_secs(7);
/// Lines of the output of a command that the person ran, before it is cut in the middle for the model.
pub const SHORT_OUTPUT: usize = 12;
/// Bytes of that output that reach the model.
const RAN_OUTPUT: usize = 4000;
/// Goes after the request, and never appears on the screen.
pub const RAN: &str = "\n\n[Commands that I ran myself in the project folder, and what they printed:";
const NOTICE: Duration = Duration::from_secs(4);
/// The opening animation rests after a while, to leave the processor alone.
const RESTLESS: Duration = Duration::from_secs(30);
/// The star moves for a while when the repository changes.
const STARLIGHT: Duration = Duration::from_secs(4);

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    New,
    Sessions,
    /// Writes the conversation to a file.
    Export,
    Plan,
    Auto,
    Undo,
    /// The messages of the conversation, to go back to one.
    Messages,
    /// What to put back, from this message on.
    BackTo(usize),
    Back {
        message: usize,
        talk: bool,
        files: bool,
    },
    Files,
    Compact,
    Test,
    Diff,
    Status,
    /// The list of skills and servers of tools.
    Extras,
    Toggle(Extra),
    HowToAddExtras,
    /// A request that the person saved, with whether it takes something after its name.
    Saved {
        name: String,
        wants_more: bool,
    },
    HowToSave,
    /// Writes down what each new conversation has to know about the project.
    Init,
    /// The list of models.
    Models,
    UseModel(PathBuf),
    /// The servers that are already open, and their models.
    Endpoints,
    /// The address and the key, as the person wrote them.
    AddEndpoint(String),
    UseEndpoint {
        url: String,
        model: String,
    },
    ForgetEndpoint(String),
    /// Downloads a model that is not here yet.
    GetModel(&'static Suggestion),
    StopModel,
    FindModelFolder,
    ModelFolder(PathBuf),
    /// The list of context sizes.
    Contexts,
    /// `None` lets Kern choose.
    UseContext(Option<usize>),
    /// The list of levels of thinking.
    Thinking,
    Think(Thinking),
    /// Turns the limit of steps on or off.
    StepLimit,
    Internet,
    /// How the model talks and what the person knows.
    Persona,
    SetPersona(Persona),
    Projects,
    OpenTab(PathBuf),
    Reopen,
    CloseTab,
    Languages,
    Speak(Language),
    Quit,
    Open(u64),
    Insert(String),
}

/// Action and shortcut. The names are in `Texts::commands`, in the same order.
pub const COMMANDS: [(Action, &str); 26] = [
    (Action::New, "Ctrl+N"),
    (Action::Sessions, "Ctrl+O"),
    (Action::Export, ""),
    (Action::Plan, "Shift+Tab"),
    (Action::Auto, "Ctrl+P"),
    (Action::Undo, ""),
    (Action::Messages, ""),
    (Action::Files, "@"),
    (Action::Test, "Ctrl+T"),
    (Action::Diff, "Ctrl+D"),
    (Action::Compact, ""),
    (Action::Projects, "Ctrl+R"),
    (Action::Reopen, ""),
    (Action::CloseTab, ""),
    (Action::Models, ""),
    (Action::Contexts, ""),
    (Action::Thinking, ""),
    (Action::Persona, ""),
    (Action::StepLimit, ""),
    (Action::Internet, ""),
    (Action::Init, ""),
    (Action::HowToSave, ""),
    (Action::Extras, ""),
    (Action::Status, ""),
    (Action::Languages, ""),
    (Action::Quit, "Ctrl+C"),
];

/// What is under the mouse, as it was last drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    /// Covers what is behind the search window.
    Nothing,
    ClosePicker,
    /// What is written in the search window; this row of it is shown.
    Query {
        row: usize,
    },
    /// Item of the search window.
    Pick(usize),
    /// The other side of the list of models.
    Side(Kind),
    /// Conversation of the opening screen.
    Recent(usize),
    /// Entry with changes, thoughts or a long output, which open and close.
    Changes(usize),
    Answer(Choice),
    /// Message box; its rows start at this one.
    Editor {
        first: usize,
    },
    Commands,
    Bottom,
    Tab(usize),
    CloseTab,
    NewTab,
    Star,
    /// The model being downloaded.
    Coming,
}

/// What only the owner of the tabs can do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wish {
    Open(PathBuf),
    /// The tabs of last time.
    Reopen,
    Close,
    Go(usize),
    /// To the next tab or to the one before.
    Step(isize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Yes,
    Always,
    No,
    Explain,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepState {
    /// The model is still writing the call.
    Drafting,
    Running,
    Done,
    Denied,
    Failed,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    User(String),
    Answer(String),
    /// What the model thought before it answered. `took` is empty while it thinks.
    Thought {
        text: String,
        since: Instant,
        took: Option<Duration>,
    },
    Step {
        name: String,
        target: String,
        state: StepState,
        summary: String,
        diff: Option<String>,
        draft: Option<Draft>,
    },
    /// A command that the person ran with `!`.
    Shell {
        id: u64,
        command: String,
        output: String,
        state: StepState,
        summary: String,
    },
    Note(String),
    Error(String),
}

/// A change as the model writes it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    /// Place of the call in the reply.
    call: usize,
    pub old: String,
    pub new: String,
}

/// A block with its lines already broken for a width, since long conversations are redrawn all the time.
pub struct Entry {
    pub block: Block,
    pub lines: Option<(u16, Vec<Row>)>,
    /// Whether the changes, or all of the text, are shown.
    pub open: bool,
}

/// What the mouse is selecting. In the conversation the rows are lines of it, so they go along when it scrolls;
/// anywhere else they are rows of the screen.
#[derive(Clone, Debug)]
pub struct Selection {
    pub talk: bool,
    from: (usize, u16),
    to: (usize, u16),
    /// The button is still down.
    held: bool,
    /// The text has to be copied when it is drawn again.
    pub wanted: bool,
}

impl Selection {
    /// Columns selected in a row.
    pub fn columns(&self, row: usize) -> Option<(u16, u16)> {
        let ((top, left), (bottom, right)) = (self.from.min(self.to), self.from.max(self.to));
        let start = if row == top { left } else { 0 };
        let end = if row == bottom { right.saturating_add(1) } else { u16::MAX };
        (top..=bottom).contains(&row).then_some((start, end))
    }

    pub fn rows(&self) -> std::ops::RangeInclusive<usize> {
        self.from.0.min(self.to.0)..=self.from.0.max(self.to.0)
    }
}

/// Where the conversation was drawn.
#[derive(Clone, Copy, Debug, Default)]
pub struct Talk {
    pub area: Rect,
    /// The line at the top.
    pub first: usize,
}

/// The button went down here and has not come up yet.
struct Press {
    place: Position,
    hit: Option<(Rect, Hit)>,
    since: Instant,
    /// Two for a double click.
    count: u8,
    down: bool,
}

/// A message of the person, in the order of the conversation.
struct Asked {
    /// Milliseconds since 1970; zero when it is not known.
    time: u64,
    /// It was answered, so the model remembers it.
    answered: bool,
}

/// How the reply is going, for the line that moves while the model works.
#[derive(Default)]
struct Pace {
    activity: Activity,
    since: Option<Instant>,
    /// Changes the order of the phrases each time.
    seed: usize,
    /// Tokens of this reply, and when the first one came.
    tokens: usize,
    first: Option<Instant>,
    /// How much of the prompt was read, in percent.
    read: Option<u8>,
}

pub struct Question {
    pub request: Approval,
    /// The command may use the network, install something or leave the project.
    pub risky: bool,
    /// How far the command reaches.
    pub note: &'static str,
    /// What the model thinks of it, when it was asked.
    pub score: Option<u16>,
    reply: Sender<Decision>,
    pub since: Instant,
    /// The person is writing what to do instead.
    pub explaining: bool,
    pub scroll: usize,
    /// Lines that do not fit on the screen.
    pub hidden: usize,
    /// The answer whose key was just pressed.
    pub leaning: Option<(Choice, Instant)>,
}

impl Question {
    /// The model never hears about a refused test run, so there is nobody to explain it to.
    pub fn explainable(&self) -> bool {
        !matches!(self.request, Approval::Verify { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Work {
    Idle,
    Failed,
    Busy { what: &'static str, since: Instant },
}

/// Name of the model and the details shown by the settings command, in the current language.
pub type About = Arc<dyn Fn() -> (String, String)>;

pub struct Info {
    pub project: String,
    pub root: PathBuf,
    pub about: About,
    /// Approved commands stay inside the project.
    pub sandbox: bool,
    pub extras: Arc<Catalog>,
    /// Where the projects already used are remembered.
    pub data: PathBuf,
    /// `None` when there is nothing to choose.
    pub models: Option<Arc<Models>>,
    /// Asks for a new look at git.
    pub look: Sender<()>,
    /// Where a command of the person tells how it goes.
    pub news: Sender<News>,
    /// How much the model thinks, in every tab.
    pub thinking: Dial,
    /// Whether a request ends after many steps, in every tab.
    pub limited: Arc<AtomicBool>,
    /// What the model reads about how to talk to this person, in every tab.
    pub persona: Arc<Mutex<String>>,
    /// Whether commands of the model have internet without asking, in every tab.
    pub internet: Arc<AtomicBool>,
    /// `None` when the model is not open yet.
    pub abilities: Arc<dyn Fn() -> Option<Abilities>>,
}

pub struct App {
    pub info: Info,
    pub entries: Vec<Entry>,
    pub editor: Editor,
    pub picker: Option<Picker>,
    pub question: Option<Question>,
    pub work: Work,
    /// Tokens in use and size of the window.
    pub context: Option<(usize, usize)>,
    /// Lines hidden below the screen; 0 follows the conversation.
    pub scroll: usize,
    /// Size of the conversation when it was last drawn.
    pub total_lines: usize,
    /// Places that react to the mouse. The latest is on top.
    pub hits: Vec<(Rect, Hit)>,
    /// Entry that was just opened or closed, and the row of the conversation where it must stay.
    pub anchor: Option<(usize, usize)>,
    pub planning: bool,
    pub sessions: Vec<Session>,
    pub home_choice: usize,
    /// Message waiting for the current task to end.
    pub queued: Option<String>,
    /// The model being downloaded, in one line.
    pub coming: Option<String>,
    /// Answers of the servers that are already on the list.
    pub heard: usize,
    pub quit: bool,
    pub wish: Option<Wish>,
    /// Not known until git answers; `Some(None)` outside a repository.
    pub git: Option<Option<RepositoryState>>,
    star_since: Instant,
    /// Already told that there is no `llama-server`.
    told_no_server: bool,
    notice: Option<(String, Instant)>,
    rules: Arc<Mutex<Rules>>,
    session: Option<Session>,
    asked: Vec<Asked>,
    store: Store,
    workspace: Workspace,
    jobs: Sender<Job>,
    cancel: Cancel,
    /// The answer being streamed, as an index in `entries`.
    streaming: Option<usize>,
    last_key: Instant,
    /// The latest letter that was part of a text, and not an answer to a question.
    last_letter: Option<Instant>,
    /// When Ctrl+C last stopped something.
    interrupted: Option<Instant>,
    /// First line of each entry, as it was last drawn.
    pub starts: Vec<usize>,
    pub talk: Talk,
    pub selection: Option<Selection>,
    /// Text that goes to the clipboard.
    pub copied: Option<String>,
    press: Option<Press>,
    pace: Pace,
    /// Stop each command that the person is running, from the oldest to the latest.
    shells: Vec<(u64, Cancel, JoinHandle<()>)>,
    /// How many commands the person ran.
    commands: u64,
    /// What was in the message box before a command took its place, while a question waits.
    aside: Option<String>,
    /// What the person ran since the last request.
    ran: Vec<String>,
}

impl App {
    pub fn new(info: Info, workspace: Workspace, store: Store, rules: Arc<Mutex<Rules>>, jobs: Sender<Job>) -> Self {
        let sessions = store.list();
        let mut editor = Editor::default();
        editor.remember(sent_before(&sessions).into_iter());
        Self {
            info,
            entries: Vec::new(),
            editor,
            picker: None,
            question: None,
            work: Work::Idle,
            context: None,
            scroll: 0,
            total_lines: 0,
            hits: Vec::new(),
            anchor: None,
            planning: false,
            sessions,
            home_choice: 0,
            queued: None,
            coming: None,
            heard: 0,
            quit: false,
            wish: None,
            git: None,
            star_since: Instant::now(),
            told_no_server: false,
            notice: None,
            rules,
            session: None,
            asked: Vec::new(),
            store,
            workspace,
            jobs,
            cancel: Cancel::default(),
            streaming: None,
            last_key: Instant::now(),
            last_letter: None,
            interrupted: None,
            starts: Vec::new(),
            talk: Talk::default(),
            selection: None,
            copied: None,
            press: None,
            pace: Pace::default(),
            shells: Vec::new(),
            commands: 0,
            aside: None,
            ran: Vec::new(),
        }
    }

    pub fn at_home(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn busy(&self) -> bool {
        matches!(self.work, Work::Busy { .. })
    }

    pub fn level(&self) -> Level {
        self.rules.lock().unwrap().level
    }

    pub fn set_level(&mut self, level: Level) {
        self.rules.lock().unwrap().level = level;
    }

    pub fn notice(&self) -> Option<&str> {
        self.notice.as_ref().filter(|(_, since)| since.elapsed() < NOTICE).map(|(text, _)| text.as_str())
    }

    pub fn mood(&self) -> Mood {
        match self.work {
            Work::Failed => Mood::Error,
            Work::Busy { .. } if self.question.is_none() => Mood::Thinking,
            _ => Mood::Waiting,
        }
    }

    /// The hole turns while the model works, and for a moment on the opening screen.
    pub fn animated(&self) -> bool {
        if self.at_home() { self.last_key.elapsed() < RESTLESS } else { self.mood() == Mood::Thinking }
    }

    pub fn star_moves(&self) -> bool {
        self.star_since.elapsed() < STARLIGHT
    }

    /// The conversation on the screen, if it was saved.
    pub fn conversation(&self) -> Option<u64> {
        self.session.as_ref().filter(|session| !session.turns.is_empty()).map(|session| session.id)
    }

    pub fn root(&self) -> &Path {
        &self.info.root
    }

    /// The person has just come to this tab.
    pub fn arrive(&mut self) {
        let now = Instant::now();
        (self.last_key, self.star_since) = (now, now);
        (self.selection, self.press) = (None, None);
        // The next key may still be meant for the other tab.
        if let Some(question) = &mut self.question {
            (question.since, question.leaning) = (now, None);
        }
        // The language may have changed since the last visit.
        self.entries.iter_mut().for_each(|entry| entry.lines = None);
        self.look();
    }

    /// Something on screen changes by itself, such as a clock or a passing notice.
    pub fn ticking(&self) -> bool {
        self.busy() || !self.shells.is_empty() || self.notice.is_some() || self.beyond() != 0
    }

    /// What the model is doing, said with some grace.
    pub fn phrase(&self) -> &'static str {
        let phrases = t().phrases[self.pace.activity as usize];
        let turns = self.pace.since.map_or(0, |since| (since.elapsed().as_secs() / PHRASE.as_secs()) as usize);
        phrases[(self.pace.seed + turns) % phrases.len()]
    }

    /// Tokens of this reply and how many come per second. The speed is zero until it can be told.
    pub fn pace(&self) -> (usize, usize) {
        let seconds = self.pace.first.map_or(0.0, |first| first.elapsed().as_secs_f32());
        (self.pace.tokens, if seconds < 1.0 { 0 } else { (self.pace.tokens as f32 / seconds).round() as usize })
    }

    /// How the reply goes, beside the phrase.
    pub fn live(&self, time: &str) -> String {
        match (self.pace(), self.pace.read) {
            ((0, _), Some(share)) if share < 100 => (t().reading)(time, share),
            ((tokens, speed), _) => (t().live)(time, tokens, speed),
        }
    }

    fn activity(&mut self, activity: Activity) {
        if self.pace.activity != activity || self.pace.since.is_none() {
            // The clock is random enough for a joke.
            let seed = now() as usize / 7;
            self.pace = Pace { activity, since: Some(Instant::now()), seed, ..std::mem::take(&mut self.pace) };
        }
    }

    pub fn tick(&mut self) {
        self.decide();
        if self.notice.is_some() && self.notice().is_none() {
            self.notice = None;
        }
        // The conversation goes on moving while the mouse waits past its edge.
        match self.beyond() {
            0 => {}
            by => {
                let size = usize::from(self.talk.area.height);
                let most = self.total_lines.saturating_sub(size);
                self.scroll = self.scroll.saturating_add_signed(-by * 2).min(most);
                self.talk.first = most - self.scroll;
                let row = if by < 0 { self.talk.first } else { self.talk.first + size.saturating_sub(1) };
                if let Some(selection) = &mut self.selection {
                    selection.to.0 = row;
                }
            }
        }
    }

    /// Which way a selection in the conversation is being pulled out of it: up, down or not at all.
    fn beyond(&self) -> isize {
        let (Some(selection), Some(press)) = (&self.selection, &self.press) else { return 0 };
        let (row, area) = (press.place.y, self.talk.area);
        match () {
            () if !selection.held || !selection.talk => 0,
            () if row < area.y => -1,
            () if row >= area.bottom() => 1,
            () => 0,
        }
    }

    pub fn tell(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), Instant::now()));
    }

    fn add(&mut self, block: Block) {
        self.entries.push(Entry { block, lines: None, open: true });
    }

    fn send(&self, job: Job) {
        let _ = self.jobs.send(job);
    }

    fn start(&mut self, what: &'static str) -> Cancel {
        self.work = Work::Busy { what, since: Instant::now() };
        self.pace = Pace::default();
        self.activity(Activity::Thinking);
        self.cancel = Cancel::default();
        self.cancel.clone()
    }

    /// Stops the current task or, without one, the latest command of the person. A server may stay open meanwhile.
    pub fn stop(&mut self) {
        if !self.busy()
            && let Some((_, shell, _)) = self.shells.last()
        {
            shell.cancel();
        }
        self.cancel.cancel();
        self.question = None;
    }

    /// Stops everything that this conversation started.
    pub fn close(&mut self) -> Vec<JoinHandle<()>> {
        self.stop();
        let stop = |(_, shell, thread): (u64, Cancel, JoinHandle<()>)| {
            shell.cancel();
            thread
        };
        self.shells.drain(..).map(stop).collect()
    }

    // ---------------------------------------------------------------- mouse

    /// Returns whether anything may have changed.
    pub fn mouse(&mut self, event: MouseEvent) -> bool {
        match event.kind {
            MouseEventKind::ScrollUp => self.wheel(true),
            MouseEventKind::ScrollDown => self.wheel(false),
            MouseEventKind::Down(MouseButton::Left) => self.press(Position::new(event.column, event.row)),
            MouseEventKind::Drag(MouseButton::Left) => self.drag(Position::new(event.column, event.row)),
            MouseEventKind::Up(MouseButton::Left) => self.release(),
            _ => return false,
        }
        true
    }

    /// A click only counts when the button comes up, because it may be the start of a selection.
    fn press(&mut self, place: Position) {
        self.selection = None;
        let before = self.press.take().filter(|press| press.place == place && press.since.elapsed() < DOUBLE);
        let count = before.map_or(1, |press| press.count % 3 + 1);
        let hit = self.hits.iter().rev().find(|(area, _)| area.contains(place)).copied();
        self.press = Some(Press { place, hit, since: Instant::now(), count, down: true });
        if count > 1 && self.picker.is_none() && self.talk.area.contains(place) {
            self.select_around(place, count == 3);
        }
    }

    fn drag(&mut self, place: Position) {
        let Some(press) = self.press.as_mut().filter(|press| press.down && press.place != place) else { return };
        let start = std::mem::replace(&mut press.place, place);
        if self.picker.is_some() {
            return;
        }
        let talk = self.selection.as_ref().map_or(self.talk.area.contains(start), |selection| selection.talk);
        let (from, to) = (self.point(start, talk), self.point(place, talk));
        let selection = self.selection.get_or_insert(Selection { talk, from, to: from, held: true, wanted: false });
        selection.to = to;
    }

    fn release(&mut self) {
        let Some(press) = self.press.as_mut() else { return };
        let (place, hit) = (press.place, press.hit.filter(|_| press.down));
        press.down = false;
        if let Some(selection) = &mut self.selection {
            (selection.held, selection.wanted) = (false, true);
        } else if let Some((area, hit)) = hit
            && area.contains(place)
        {
            self.click(hit, place.x - area.x, place.y - area.y, area.width);
        }
    }

    /// A place of the screen as a selection counts it.
    fn point(&self, place: Position, talk: bool) -> (usize, u16) {
        if !talk {
            return (place.y.into(), place.x);
        }
        let area = self.talk.area;
        let row = place.y.clamp(area.y, area.bottom().saturating_sub(1)) - area.y;
        // Past the edge, everything up to there.
        let column = match () {
            () if place.y < area.y => 0,
            () if place.y >= area.bottom() => area.width,
            () => place.x.saturating_sub(area.x).min(area.width),
        };
        (self.talk.first + usize::from(row), column)
    }

    /// Selects the word under the mouse, or the whole line.
    fn select_around(&mut self, place: Position, line: bool) {
        let (row, column) = self.point(place, true);
        let Some(found) = self.row(row) else { return };
        let (from, to) = if line {
            let joined = |row: usize| self.row(row).is_some_and(|row| row.joined);
            let first = (0..=row).rev().find(|&row| !joined(row)).unwrap_or(row);
            let last = (row + 1..).find(|&row| !joined(row)).map_or(row, |row| row - 1);
            ((first, 0), (last, u16::MAX))
        } else {
            let word = found.word(column);
            if word.is_empty() {
                return;
            }
            ((row, word.start), (row, word.end - 1))
        };
        self.selection = Some(Selection { talk: true, from, to, held: true, wanted: false });
    }

    /// One line of the conversation. The empty ones between two entries are `None`.
    pub fn row(&self, line: usize) -> Option<&Row> {
        let entry = self.starts.partition_point(|&start| start <= line).checked_sub(1)?;
        let (_, rows) = self.entries.get(entry)?.lines.as_ref()?;
        rows.get(line - self.starts[entry])
    }

    /// The selected text of the conversation.
    pub fn selected_text(&self) -> String {
        let Some(selection) = &self.selection else { return String::new() };
        let last = self.total_lines.saturating_sub(1);
        let rows = selection.rows().filter(|&row| row <= last);
        text::copy(rows.filter_map(|row| selection.columns(row).map(|(from, to)| (self.row(row), from, to))))
    }

    fn wheel(&mut self, up: bool) {
        if let Some(picker) = &mut self.picker {
            picker.scroll(if up { -1 } else { 1 });
            return;
        }
        // The question takes the wheel only while its changes do not fit on the screen.
        let scroll = match &mut self.question {
            Some(question) if question.hidden > 0 => {
                question.scroll =
                    if up { question.scroll.saturating_sub(WHEEL) } else { question.scroll.saturating_add(WHEEL) };
                return;
            }
            _ => &mut self.scroll,
        };
        *scroll = if up { scroll.saturating_add(WHEEL) } else { scroll.saturating_sub(WHEEL) };
    }

    fn click(&mut self, hit: Hit, column: u16, row: u16, width: u16) {
        match hit {
            Hit::Nothing => {}
            Hit::ClosePicker => self.picker = None,
            Hit::Query { row } => {
                if let Some(picker) = &mut self.picker {
                    picker.query.click(width.into(), row, column.into());
                }
            }
            Hit::Pick(index) => {
                if let Some(picker) = &mut self.picker {
                    picker.selected = index;
                    self.pick();
                }
            }
            Hit::Side(kind) => self.show_side(kind),
            Hit::Recent(index) => {
                if let Some(id) = self.recent().get(index).map(|session| session.id) {
                    self.act(Action::Open(id));
                }
            }
            Hit::Changes(entry) => self.toggle(entry),
            Hit::Answer(choice) => {
                // The button may have appeared under a click meant for something else.
                if self.question.as_ref().is_some_and(|question| question.since.elapsed() >= TYPING) {
                    self.choose(choice);
                }
            }
            Hit::Editor { first } => {
                if self.question.as_ref().is_some_and(|question| !question.explaining) {
                    self.choose(Choice::Explain);
                }
                self.editor.click(width.into(), first + usize::from(row), column.into());
            }
            Hit::Commands => self.open_commands(),
            Hit::Bottom => self.scroll = 0,
            Hit::Coming => self.act(Action::Models),
            Hit::Tab(index) => self.wish = Some(Wish::Go(index)),
            Hit::CloseTab => self.act(Action::CloseTab),
            Hit::NewTab => self.act(Action::Projects),
            Hit::Star => {
                if let Some(state) = &self.git {
                    let said: Vec<String> = facts(state.as_ref()).into_iter().map(|(text, _)| text).collect();
                    self.tell(format!("{}: {}", Stage::of(state.as_ref()).name(), said.join(", ")));
                    self.star_since = Instant::now();
                }
            }
        }
    }

    /// Opens or closes the changes of one step, which stays where it is on the screen.
    fn toggle(&mut self, index: usize) {
        let Some(entry) = self.entries.get_mut(index) else { return };
        entry.open = !entry.open;
        entry.lines = None;
        let row = self.hits.iter().find(|(_, hit)| *hit == Hit::Changes(index)).map_or(0, |(area, _)| area.y);
        self.anchor = Some((index, row.into()));
    }

    // ---------------------------------------------------------------- keys

    pub fn paste(&mut self, text: &str) {
        self.last_key = Instant::now();
        let choosing = self.choosing();
        match &mut self.picker {
            Some(picker) => {
                picker.write(text);
                self.suggest();
            }
            None if choosing => {}
            None => self.editor.insert(text),
        }
    }

    pub fn key(&mut self, mut key: KeyEvent) {
        // Windows tells AltGr as Ctrl+Alt, and in many keyboards `/`, `@` or `{` need it.
        if cfg!(windows)
            && matches!(key.code, KeyCode::Char(_))
            && key.modifiers.contains(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            key.modifiers -= KeyModifiers::CONTROL | KeyModifiers::ALT;
        }
        let typed_before = self.last_key;
        self.last_key = Instant::now();
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let selected = self.selection.take();
        if ctrl && matches!(key.code, KeyCode::Char('c' | 'C')) {
            // With something selected it copies, as everywhere else. Again, and it stops things as usual.
            if let Some(selection) = selected.filter(|selection| selection.talk) {
                self.selection = Some(selection);
                self.copied = Some(self.selected_text());
                self.selection = None;
                return;
            }
            return self.interrupt();
        }
        // Tabs change even with a question open, because it stays there waiting.
        if key.modifiers.contains(KeyModifiers::ALT) {
            self.wish = match key.code {
                KeyCode::Left => Some(Wish::Step(-1)),
                KeyCode::Right => Some(Wish::Step(1)),
                KeyCode::Char(digit @ '1'..='9') => Some(Wish::Go(digit as usize - '1' as usize)),
                _ => None,
            };
            if self.wish.is_some() {
                return;
            }
        }
        if self.picker.is_some() {
            self.key_in_picker(key, ctrl);
        } else if self.choosing() {
            self.key_in_question(key, typed_before);
        } else {
            self.key_in_editor(key, ctrl);
        }
        if self.editor.is_empty()
            && let Some(aside) = self.aside.take()
        {
            self.editor.insert(&aside);
        }
    }

    /// The keys answer the question, unless the person is writing what to change or a command with `!`.
    pub fn choosing(&self) -> bool {
        self.question.as_ref().is_some_and(|question| !question.explaining)
            && !self.editor.text().trim_start().starts_with('!')
    }

    /// Ctrl+C stops the smallest thing first and only leaves when there is nothing else to stop.
    fn interrupt(&mut self) {
        if self.picker.is_some() {
            self.picker = None;
        } else if self.busy() || !self.shells.is_empty() {
            self.stop();
            self.interrupted = Some(Instant::now());
        } else if self.interrupted.is_some_and(|at| at.elapsed() < INSISTING) {
            // The task ended between two presses. Neither Kern nor a message that waited for its turn should go.
        } else if !self.editor.is_empty() {
            self.editor.clear();
        } else {
            self.wish = Some(Wish::Close);
        }
    }

    fn key_in_picker(&mut self, key: KeyEvent, ctrl: bool) {
        let Some(picker) = &mut self.picker else { return };
        match key.code {
            KeyCode::Esc => self.picker = None,
            KeyCode::Char('k') if ctrl => self.picker = None,
            KeyCode::Up => picker.step(-1),
            KeyCode::Down => picker.step(1),
            // Erasing past the start closes it, as if the `/` had been erased.
            KeyCode::Backspace if picker.query.is_empty() => self.picker = None,
            KeyCode::Backspace if ctrl => picker.rewrite(Editor::delete_word),
            KeyCode::Backspace => picker.rewrite(Editor::backspace),
            KeyCode::Delete => picker.rewrite(Editor::delete),
            KeyCode::Char('u') if ctrl => picker.rewrite(Editor::clear),
            KeyCode::Char('w' | 'h') if ctrl => picker.rewrite(Editor::delete_word),
            KeyCode::Left => return picker.query.left(),
            KeyCode::Right => return picker.query.right(),
            KeyCode::Home => return picker.query.home(),
            KeyCode::End => return picker.query.end(),
            KeyCode::Tab if matches!(picker.kind, Kind::Projects | Kind::ModelFolder) => picker.complete(),
            KeyCode::Tab | KeyCode::BackTab if picker.sides().is_some() => return self.next_side(),
            KeyCode::Enter | KeyCode::Tab => return self.pick(),
            KeyCode::Char(letter) if !ctrl && !key.modifiers.contains(KeyModifiers::ALT) => {
                picker.write(letter.encode_utf8(&mut [0; 4]))
            }
            _ => return,
        }
        self.suggest();
    }

    pub fn show_side(&mut self, side: Kind) {
        self.act(if side == Kind::Endpoints { Action::Endpoints } else { Action::Models });
    }

    pub fn next_side(&mut self) {
        let Some(sides) = self.picker.as_ref().and_then(Picker::sides) else { return };
        let now = self.picker.as_ref().map(|picker| picker.kind);
        self.show_side(sides.into_iter().find(|(kind, _)| Some(*kind) != now).map_or(Kind::Models, |(kind, _)| kind));
    }

    /// Keeps the list of projects in step with what is being written.
    pub fn suggest(&mut self) {
        let Some(picker) = &self.picker else { return };
        if picker.kind == Kind::Endpoints {
            let items = self.endpoints(picker.query.text());
            if let Some(picker) = &mut self.picker {
                picker.items = items;
                picker.selected = picker.selected.min(picker.found().len().saturating_sub(1));
            }
            return;
        }
        if picker.kind == Kind::Contexts {
            let written = picker.query.text().trim().parse().ok().filter(|tokens| *tokens >= models::LEAST_CONTEXT);
            let items = self.contexts(written);
            if let Some(picker) = &mut self.picker {
                picker.items = items;
            }
            return;
        }
        if picker.kind == Kind::Persona {
            let items = persona_items(&Persona::load(&self.info.data), picker.query.text());
            if let Some(picker) = &mut self.picker {
                picker.items = items;
            }
            return;
        }
        let action = match picker.kind {
            Kind::Projects => Action::OpenTab,
            Kind::ModelFolder => Action::ModelFolder,
            _ => return,
        };
        let path = projects::is_path(picker.query.text());
        if !path && !picker.lists_paths {
            return;
        }
        let item = |(label, path)| Item { label, detail: String::new(), action: action(path) };
        let items = if path {
            projects::complete(picker.query.text()).into_iter().map(item).collect()
        } else if picker.kind == Kind::ModelFolder {
            Vec::new()
        } else {
            self.known_projects()
        };
        if let Some(picker) = &mut self.picker {
            (picker.items, picker.lists_paths) = (items, path);
        }
    }

    fn known_projects(&self) -> Vec<Item> {
        let item = |path: PathBuf| Item {
            label: projects::name(&path),
            detail: projects::place(&path, 40),
            action: Action::OpenTab(path),
        };
        projects::suggestions(&self.info.data, &self.info.root).into_iter().map(item).collect()
    }

    pub fn pick(&mut self) {
        let Some(picker) = &self.picker else { return };
        let Some(action) = picker.chosen() else { return };
        // Whoever picks how it talks usually also says what they know.
        let stays =
            matches!(action, Action::SetPersona(_)).then(|| if picker.query.is_empty() { picker.selected } else { 0 });
        self.picker = None;
        self.act(action);
        if let Some(selected) = stays {
            self.act(Action::Persona);
            self.picker.iter_mut().for_each(|picker| picker.selected = selected.min(picker.items.len() - 1));
        }
    }

    fn key_in_question(&mut self, key: KeyEvent, typed_before: Instant) {
        let Some(question) = &mut self.question else { return };
        let leaning = question.leaning.take();
        match key.code {
            KeyCode::Up => question.scroll = question.scroll.saturating_sub(1),
            KeyCode::Down => question.scroll += 1,
            KeyCode::PageUp => question.scroll = question.scroll.saturating_sub(10),
            KeyCode::PageDown => question.scroll += 10,
            KeyCode::Tab => self.choose(Choice::Explain),
            KeyCode::Esc => self.stop(),
            KeyCode::Enter => {
                if let Some((choice, _)) = leaning {
                    self.choose(choice);
                }
            }
            // Ctrl+T runs the tests elsewhere, and must not allow everything here.
            KeyCode::Char(_) if key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {}
            KeyCode::Char(letter) => {
                // The rest of a word that began with this question open is not an answer either.
                if self.last_letter.is_some_and(|at| at.elapsed() < TYPING) {
                    self.last_letter = Some(Instant::now());
                    return;
                }
                let was_writing = typed_before <= question.since && question.since - typed_before < TYPING;
                if was_writing && question.since.elapsed() < TYPING {
                    self.last_letter = Some(Instant::now());
                    return;
                }
                if letter == '!' {
                    // The question waits while the person writes and runs a command.
                    if !self.editor.is_empty() {
                        self.aside = Some(self.editor.text().to_string());
                        self.editor.clear();
                    }
                    return self.editor.insert("!");
                }
                let (letter, texts) = (letter.to_ascii_uppercase(), t());
                let choice = if letter == texts.yes_key {
                    Some(Choice::Yes)
                } else if letter == texts.always_key {
                    Some(Choice::Always)
                } else if letter == texts.no_key {
                    Some(Choice::No)
                } else {
                    None
                };
                match (leaning, choice) {
                    (None, Some(choice)) => question.leaning = Some((choice, Instant::now())),
                    // No message starts with the same letter twice, so the person is insisting.
                    (Some((before, _)), Some(choice)) if before == choice => self.choose(choice),
                    _ => self.last_letter = Some(Instant::now()),
                }
            }
            _ => {}
        }
    }

    /// The letter that answers a question was not the start of a word.
    fn decide(&mut self) {
        if let Some((choice, at)) = self.question.as_ref().and_then(|question| question.leaning)
            && at.elapsed() >= DECIDED
        {
            self.choose(choice);
        }
    }

    pub fn choose(&mut self, choice: Choice) {
        let Some(question) = &mut self.question else { return };
        match choice {
            Choice::Yes => self.answer(Decision::Yes),
            Choice::No => self.answer(false.into()),
            Choice::Explain => question.explaining = question.explainable(),
            Choice::Always => {
                let mut rules = self.rules.lock().unwrap();
                match &question.request {
                    Approval::Command { command } | Approval::Verify { command, .. } => {
                        rules.commands.insert(command.clone());
                    }
                    Approval::Internet { command } => {
                        rules.internet.insert(command.clone());
                    }
                    Approval::External { source, tool, .. } => {
                        rules.tools.insert((source.clone(), tool.clone()));
                    }
                    Approval::Write { .. } => rules.all_edits = true,
                    Approval::Commit { .. } => return, // each commit is its own decision
                }
                drop(rules);
                self.answer(Decision::Yes);
            }
        }
    }

    pub fn answer(&mut self, decision: Decision) {
        if let Some(question) = self.question.take() {
            let _ = question.reply.send(decision);
        }
    }

    fn key_in_editor(&mut self, key: KeyEvent, ctrl: bool) {
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let explaining = self.question.is_some();
        match key.code {
            KeyCode::Enter if alt || key.modifiers.contains(KeyModifiers::SHIFT) => self.editor.insert("\n"),
            KeyCode::Char('j') if ctrl => self.editor.insert("\n"),
            KeyCode::Enter => self.submit(),
            KeyCode::Esc if explaining => {
                self.editor.clear();
                self.question.as_mut().unwrap().explaining = false;
            }
            KeyCode::Esc if self.busy() || !self.shells.is_empty() => self.stop(),
            KeyCode::Esc => self.scroll = 0,
            KeyCode::Char(letter) if ctrl && !explaining => match letter {
                'k' => self.open_commands(),
                'd' => self.act(Action::Diff),
                'n' => self.act(Action::New),
                'o' => self.act(Action::Sessions),
                'r' => self.act(Action::Projects),
                'p' => self.act(Action::Auto),
                't' => self.act(Action::Test),
                // Many terminals send Ctrl+Backspace as Ctrl+H.
                'w' | 'h' => self.editor.delete_word(),
                'a' => self.editor.home(),
                'e' => self.editor.end(),
                'u' => self.editor.clear(),
                _ => {}
            },
            KeyCode::Char('/') if self.editor.is_empty() && !explaining => self.open_commands(),
            KeyCode::Char('@') if !explaining => self.act(Action::Files),
            // What Option+arrow sends in many terminals of a Mac.
            KeyCode::Char('b') if alt => self.editor.word_left(),
            KeyCode::Char('f') if alt => self.editor.word_right(),
            KeyCode::Char(letter) if !ctrl && !alt => self.editor.insert(letter.encode_utf8(&mut [0; 4])),
            KeyCode::BackTab if !explaining => self.act(Action::Plan),
            KeyCode::Backspace if alt || ctrl => self.editor.delete_word(),
            KeyCode::Backspace => self.editor.backspace(),
            KeyCode::Delete => self.editor.delete(),
            KeyCode::Left if ctrl => self.editor.word_left(),
            KeyCode::Right if ctrl => self.editor.word_right(),
            KeyCode::Left => self.editor.left(),
            KeyCode::Right => self.editor.right(),
            KeyCode::Home => self.editor.home(),
            KeyCode::End => self.editor.end(),
            KeyCode::PageUp => self.scroll += 10,
            KeyCode::PageDown => self.scroll = self.scroll.saturating_sub(10),
            // Above the first conversation are the messages already sent.
            KeyCode::Up if self.at_home() && self.editor.is_empty() && self.home_choice > 0 => self.home_choice -= 1,
            KeyCode::Down if self.at_home() && self.editor.is_empty() => {
                self.home_choice = (self.home_choice + 1).min(self.recent().len().saturating_sub(1));
            }
            KeyCode::Up => self.editor.up(),
            KeyCode::Down => self.editor.down(),
            _ => {}
        }
    }

    /// The conversations offered on the opening screen.
    pub fn recent(&self) -> &[Session] {
        &self.sessions[..self.sessions.len().min(3)]
    }

    pub fn submit(&mut self) {
        if self.editor.text().trim().is_empty() {
            if self.at_home()
                && let Some(session) = self.recent().get(self.home_choice)
            {
                self.act(Action::Open(session.id));
            }
            return;
        }
        let command = self.running_command().map(str::to_string);
        let text = self.editor.send();
        if let Some(command) = command {
            return self.run(command);
        }
        if self.question.as_ref().is_some_and(Question::explainable) {
            return self.answer(Decision::No { reason: Some(text) });
        }
        self.request(text);
    }

    /// Asks it now, or when the model is free.
    fn request(&mut self, text: String) {
        let text = saved::expand(&self.info.root, text);
        if self.busy() {
            // Only one can wait, so a second one joins it.
            self.queued = Some(self.queued.take().map_or(text.clone(), |before| format!("{before}\n{text}")));
        } else if self.info.models.as_ref().is_some_and(|models| models.missing()) {
            // The message waits in the box while the person picks.
            self.editor.insert(&text);
            if self.coming.is_some() {
                return self.tell(t().model_on_the_way);
            }
            self.act(Action::Models);
            self.tell(t().choose_first);
        } else {
            self.ask(text);
        }
    }

    /// Starts by the choice of a model when there is none.
    pub fn welcome(&mut self) {
        if self.info.models.as_ref().is_some_and(|models| models.missing()) {
            self.act(Action::Models);
            self.tell(t().choose_first);
        }
    }

    /// The command in the message box, when it starts with `!`.
    pub fn running_command(&self) -> Option<&str> {
        let command = self.editor.text().trim_start().strip_prefix('!')?.trim();
        (!self.question.as_ref().is_some_and(|question| question.explaining) && !command.is_empty()).then_some(command)
    }

    /// Runs what the person wrote. The model hears about it with the next request.
    fn run(&mut self, command: String) {
        let cancel = Cancel::default();
        self.commands += 1;
        let id = self.commands;
        self.scroll = 0;
        let (output, summary) = Default::default();
        self.add(Block::Shell { id, command: command.clone(), output, state: StepState::Running, summary });
        let thread = worker::run_command(id, command, self.info.root.clone(), cancel.clone(), self.info.news.clone());
        self.shells.push((id, cancel, thread));
    }

    /// What the commands that are still open, such as a server, printed so far.
    fn still_running(&self) -> Vec<String> {
        let said = |entry: &Entry| match &entry.block {
            Block::Shell { command, output, state: StepState::Running, .. } => {
                Some(format!("$ {command}\n{}\n(still running)", kern_tools::shorten(output, RAN_OUTPUT)))
            }
            _ => None,
        };
        self.entries.iter().filter_map(said).collect()
    }

    fn ask(&mut self, text: String) {
        let conversation = self.session.get_or_insert_with(|| Session::new(&text)).id;
        let moment = Moment { conversation, time: now() };
        self.asked.push(Asked { time: moment.time, answered: false });
        self.rules.lock().unwrap().all_edits = false;
        self.add(Block::User(text.clone()));
        self.scroll = 0;
        self.streaming = None;
        let cancel = self.start(t().thinking);
        let mut ran = std::mem::take(&mut self.ran);
        ran.extend(self.still_running());
        let ran = if ran.is_empty() { String::new() } else { format!("{RAN}\n{}\n]", ran.join("\n")) };
        self.send(Job::Ask { text, ran, moment, cancel });
    }

    pub fn open_commands(&mut self) {
        let items = COMMANDS.iter().zip(t().commands).map(|((action, shortcut), (name, slash))| Item {
            label: name.into(),
            detail: format!("{shortcut:<11}{slash:>12}"),
            action: action.clone(),
        });
        let own = saved::find(&self.info.root).into_iter().map(|saved| Item {
            detail: format!("/{}", saved.name),
            action: Action::Saved { wants_more: saved.wants_more(), name: saved.name },
            label: saved.about,
        });
        self.picker = Some(Picker::new(Kind::Commands, items.chain(own).collect()));
    }

    // ---------------------------------------------------------------- commands

    pub fn act(&mut self, action: Action) {
        let needs_rest = matches!(
            action,
            Action::New
                | Action::Sessions
                | Action::Export
                | Action::Open(_)
                | Action::Undo
                | Action::Messages
                | Action::BackTo(_)
                | Action::Back { .. }
                | Action::Compact
                | Action::Test
                | Action::Plan
                | Action::Toggle(_)
        );
        if needs_rest && self.busy() {
            return self.tell(t().wait_or_stop);
        }
        match action {
            Action::New => {
                self.leave_conversation();
                self.send(Job::History(Vec::new()));
            }
            Action::Sessions if self.sessions.is_empty() => self.tell(t().no_sessions),
            Action::Sessions => {
                let item =
                    |s: &Session| Item { label: s.title.clone(), detail: age(s.updated), action: Action::Open(s.id) };
                self.picker = Some(Picker::new(Kind::Sessions, self.sessions.iter().map(item).collect()));
            }
            Action::Export => {
                let Some(session) = self.session.as_ref().filter(|session| !session.turns.is_empty()) else {
                    return self.tell(t().no_messages);
                };
                match export::save(session, &self.info.project) {
                    Ok(path) => self.add(Block::Note((t().exported)(&path.display().to_string()))),
                    Err(error) => self.tell((t().not_saved)(&error.to_string())),
                }
            }
            Action::Open(id) => self.open(id),
            Action::Plan => {
                self.planning = !self.planning;
                self.send(Job::Plan(self.planning));
                self.tell(if self.planning { t().planning_on } else { t().planning_off });
            }
            Action::Auto => {
                let mut rules = self.rules.lock().unwrap();
                rules.level = rules.level.next(self.info.sandbox);
                let level = rules.level;
                drop(rules);
                self.tell(match level {
                    Level::Ask => t().auto_off,
                    Level::Edit => t().auto_on,
                    Level::Score => t().score_on,
                });
            }
            Action::Undo => {
                self.start(t().undoing);
                self.activity(Activity::Tidying);
                self.send(Job::Undo);
            }
            Action::Messages => {
                let item = |(index, text): (usize, &str)| Item {
                    label: text.lines().next().unwrap_or_default().into(),
                    detail: String::new(),
                    action: Action::BackTo(index),
                };
                let items: Vec<Item> = self.messages().enumerate().map(|(i, (_, text))| item((i, text))).collect();
                if items.is_empty() {
                    return self.tell(t().no_messages);
                }
                let picker = Picker { selected: items.len() - 1, ..Picker::new(Kind::Messages, items) };
                self.picker = Some(picker);
            }
            Action::BackTo(message) => self.offer_to_go_back(message),
            Action::Back { message, talk, files: false } if talk => self.forget_from(message),
            Action::Back { message, talk, .. } => {
                let Some(since) = self.moment(message) else { return };
                self.start(t().undoing);
                self.activity(Activity::Tidying);
                self.send(Job::Back { since, message: talk.then_some(message) });
            }
            Action::Compact => {
                self.start(t().shortening);
                self.activity(Activity::Tidying);
                self.send(Job::Compact);
            }
            Action::Test => {
                let cancel = self.start(t().running_tests);
                self.activity(Activity::Testing);
                self.step("verify", "");
                self.send(Job::Test { cancel });
            }
            Action::Files => {
                let root = self.workspace.root().to_path_buf();
                let names = self.workspace.files(&root).take(5000).map(|file| self.workspace.relative(&file));
                let items =
                    names.map(|name| Item { label: name.clone(), detail: String::new(), action: Action::Insert(name) });
                self.picker = Some(Picker::new(Kind::Files, items.collect()));
            }
            Action::Insert(name) => {
                if !self.editor.is_empty() && !self.editor.text().ends_with(char::is_whitespace) {
                    self.editor.insert(" ");
                }
                self.editor.insert(&format!("{name} "));
            }
            Action::Status => {
                let (_, details) = (self.info.about)();
                self.add(Block::Note(details));
            }
            Action::Extras => self.picker = Some(Picker::new(Kind::Extras, self.extras())),
            Action::Toggle(extra) => {
                let place = self.info.extras.list(&self.info.root).iter().position(|other| *other == extra);
                match self.info.extras.toggle(&extra) {
                    Ok(()) => self.send(Job::Extras(self.info.extras.open(&self.info.root))),
                    Err(error) => self.tell((t().not_saved)(&error.to_string())),
                }
                // The list stays open, to change another.
                let picker = Picker { selected: place.unwrap_or(0), ..Picker::new(Kind::Extras, self.extras()) };
                self.picker = Some(picker);
            }
            Action::Saved { name, wants_more: false } => self.request(format!("/{name}")),
            Action::Saved { name, .. } => self.editor.insert(&format!("/{name} ")),
            Action::HowToSave => {
                let path = config::commands_folder().map(|path| projects::shown(&path)).unwrap_or_default();
                self.add(Block::Note((t().how_to_save)(&path)));
            }
            Action::Init => self.request((t().init)(kern_core::instruction_file(&self.info.root))),
            Action::HowToAddExtras => {
                let path = |path: Result<PathBuf, String>| path.map(|path| projects::shown(&path)).unwrap_or_default();
                self.add(Block::Note((t().how_to_add)(&path(config::skills_folder()), &path(config::file()))));
            }
            Action::Models => match self.info.models.clone() {
                Some(models) => self.picker = Some(Picker::new(Kind::Models, model_items(&models))),
                None => self.act(Action::Status),
            },
            Action::UseModel(path) => self.use_model(&path),
            Action::Endpoints => {
                let Some(models) = &self.info.models else { return self.act(Action::Status) };
                models.endpoints.ask();
                self.picker = Some(Picker::new(Kind::Endpoints, self.endpoints("")));
            }
            Action::AddEndpoint(text) => {
                let Some(models) = &self.info.models else { return };
                let Some((url, key)) = endpoints::read(&text) else { return };
                if let Err(error) = models.endpoints.add(&url, key) {
                    self.tell((t().not_saved)(&error.to_string()));
                }
                // The list stays open, to show what the server has.
                self.picker = Some(Picker::new(Kind::Endpoints, self.endpoints("")));
            }
            Action::UseEndpoint { url, model } => {
                let Some(models) = &self.info.models else { return };
                match models.choose_served(&url, &model) {
                    Ok(()) => self.tell((t().endpoint_chosen)(&model, endpoints::shown(&url))),
                    Err(error) => self.tell((t().not_saved)(&error.to_string())),
                }
                self.context = None;
            }
            Action::ForgetEndpoint(url) => {
                let Some(models) = &self.info.models else { return };
                if let Err(error) = models.forget_server(&url) {
                    self.tell((t().not_saved)(&error.to_string()));
                }
                self.picker = Some(Picker::new(Kind::Endpoints, self.endpoints("")));
            }
            Action::Contexts => match self.info.models.as_ref().and_then(|models| models.fixed_context()) {
                Some(tokens) => self.tell((t().context_is_fixed)(tokens)),
                None if self.info.models.as_ref().is_some_and(|models| models.served().is_some()) => {
                    self.tell(t().context_of_server);
                }
                None => match self.contexts(None) {
                    items if items.is_empty() => self.act(Action::Models),
                    items => self.picker = Some(Picker::new(Kind::Contexts, items)),
                },
            },
            Action::UseContext(context) => {
                let Some(models) = self.info.models.clone() else { return };
                let Some(path) = models.chosen() else { return };
                match (models.set_context(&path, context), models.options()) {
                    (Err(error), _) => self.tell((t().not_saved)(&error.to_string())),
                    (Ok(()), options) => self.tell((t().context_chosen)(options.map_or(0, |options| options.context))),
                }
                self.context = None;
            }
            Action::Thinking => {
                let levels = match (self.info.abilities)() {
                    Some(abilities) if !abilities.thinks() => return self.tell(t().does_not_think),
                    Some(abilities) => abilities.levels(),
                    None => &Thinking::ALL,
                };
                // A model that always thinks does it as little as it can.
                let now = self.info.thinking.get();
                let now = if levels.contains(&now) { now } else { levels[0] };
                let item = |level: &Thinking| {
                    let (name, detail) = t().thinking_levels[*level as usize];
                    let mark = if *level == now { "● " } else { "" };
                    Item { label: format!("{mark}{name}"), detail: detail.into(), action: Action::Think(*level) }
                };
                self.picker = Some(Picker::new(Kind::Thinking, levels.iter().map(item).collect()));
            }
            Action::StepLimit => {
                let on = !self.info.limited.fetch_xor(true, Ordering::Relaxed);
                match config::save_step_limit(&self.info.data, on) {
                    Ok(()) => self.tell(t().step_limit_set[usize::from(on)]),
                    Err(error) => self.tell((t().not_saved)(&error.to_string())),
                }
            }
            Action::Internet => {
                let on = !self.info.internet.fetch_xor(true, Ordering::Relaxed);
                match config::save_internet(&self.info.data, on) {
                    Ok(()) => self.tell(t().internet_set[usize::from(on)]),
                    Err(error) => self.tell((t().not_saved)(&error.to_string())),
                }
            }
            Action::Persona => {
                self.picker = Some(Picker::new(Kind::Persona, persona_items(&Persona::load(&self.info.data), "")));
            }
            Action::SetPersona(persona) => {
                *self.info.persona.lock().unwrap() = persona.prompt();
                if let Err(error) = persona.save(&self.info.data) {
                    self.tell((t().not_saved)(&error.to_string()));
                }
            }
            Action::Think(level) => {
                self.info.thinking.set(level);
                match config::save_thinking(&self.info.data, level) {
                    Ok(()) => self.tell((t().thinking_set)(t().thinking_levels[level as usize].0)),
                    Err(error) => self.tell((t().not_saved)(&error.to_string())),
                }
            }
            Action::GetModel(model) => {
                let Some(models) = &self.info.models else { return };
                let folder = projects::shown(&models.home(model));
                let server = models.machine().server;
                models.download(model);
                self.tell((t().downloading_to)(&folder));
                if !server {
                    self.tell_no_server();
                }
            }
            Action::StopModel => {
                if let Some(models) = &self.info.models {
                    models.stop_download();
                }
            }
            Action::FindModelFolder => {
                let mut picker = Picker::new(Kind::ModelFolder, Vec::new());
                picker.write(&format!("~{}", std::path::MAIN_SEPARATOR));
                self.picker = Some(picker);
                self.suggest();
            }
            Action::ModelFolder(path) => {
                let Some(models) = &self.info.models else { return };
                let count = models.add_folder(&path);
                if count == 0 {
                    self.act(Action::FindModelFolder);
                    return self.tell((t().no_models_in)(&projects::shown(&path)));
                }
                self.act(Action::Models);
            }
            Action::Diff => {
                let changes = |entry: &Entry| matches!(entry.block, Block::Step { diff: Some(_), .. });
                match self.entries.iter().rposition(changes) {
                    Some(index) => self.toggle(index),
                    None => self.tell(t().no_changes_yet),
                }
            }
            Action::Projects => self.picker = Some(Picker::new(Kind::Projects, self.known_projects())),
            Action::OpenTab(path) => self.wish = Some(Wish::Open(path)),
            Action::Reopen => self.wish = Some(Wish::Reopen),
            Action::CloseTab => self.wish = Some(Wish::Close),
            Action::Languages => {
                let item = |language: Language| Item {
                    label: language.name().into(),
                    detail: String::new(),
                    action: Action::Speak(language),
                };
                self.picker = Some(Picker::new(Kind::Languages, Language::ALL.map(item).into()));
            }
            Action::Speak(language) => {
                language.set();
                self.entries.iter_mut().for_each(|entry| entry.lines = None);
                // One choice for everything, also when the demo changes it.
                let saved = data_folder().and_then(|data| language.save(&data).map_err(|error| error.to_string()));
                if let Err(error) = saved {
                    self.tell(error);
                }
            }
            Action::Quit => {
                self.stop();
                self.quit = true;
            }
        }
    }

    fn extras(&self) -> Vec<Item> {
        let item = |extra: Extra| {
            let mark = if self.info.extras.is_on(&extra) { "●" } else { "○" };
            let (name, detail) = match &extra {
                Extra::Skill { name, description, .. } => (name, format!("Skill · {}", short(description, 44))),
                Extra::Web => (&t().web_name.into(), t().web_about.into()),
                Extra::Server { name, tools: 0 } => (name, "MCP".into()),
                Extra::Server { name, tools } => (name, format!("MCP · {}", (t().tools)(*tools))),
            };
            Item { label: format!("{mark} {name}"), detail, action: Action::Toggle(extra) }
        };
        let add = Item { label: t().add_extra.into(), detail: String::new(), action: Action::HowToAddExtras };
        self.info.extras.list(&self.info.root).into_iter().map(item).chain([add]).collect()
    }

    /// The models of each server, and what the person is writing if it looks like an address.
    fn endpoints(&self, written: &str) -> Vec<Item> {
        let Some(models) = &self.info.models else { return Vec::new() };
        let (known, chosen) = (models.endpoints.list(), models.served());
        let mut items = Vec::new();
        if let Some((url, _)) = endpoints::read(written) {
            let label = (t().ask_endpoint)(endpoints::shown(&url));
            items.push(Item { label, detail: String::new(), action: Action::AddEndpoint(written.into()) });
        }
        for server in &known {
            let place = endpoints::shown(&server.url);
            let note = match &server.state {
                State::Ready(names) if !names.is_empty() => {
                    items.extend(names.iter().map(|name| {
                        let on = chosen.as_ref().is_some_and(|(url, model)| *url == server.url && model == name);
                        Item {
                            label: format!("{}{name}", if on { "● " } else { "" }),
                            detail: place.into(),
                            action: Action::UseEndpoint { url: server.url.clone(), model: name.clone() },
                        }
                    }));
                    continue;
                }
                State::Ready(_) => t().endpoint_empty,
                State::Asking => t().endpoint_asking,
                State::Locked => t().endpoint_locked,
                State::Silent => t().endpoint_silent,
            };
            items.push(Item { label: place.into(), detail: note.into(), action: Action::Endpoints });
        }
        if known.is_empty() && written.is_empty() {
            let usual = |(name, place): (&str, &str)| Item {
                label: name.into(),
                detail: place.into(),
                action: Action::AddEndpoint(place.into()),
            };
            items.extend(endpoints::USUAL.map(usual));
        }
        items.extend(known.into_iter().map(|server| Item {
            label: (t().forget_endpoint)(endpoints::shown(&server.url)),
            detail: String::new(),
            action: Action::ForgetEndpoint(server.url),
        }));
        items
    }

    /// The sizes that the chosen model accepts, with a number that the person wrote.
    fn contexts(&self, written: Option<usize>) -> Vec<Item> {
        let Some(models) = &self.info.models else { return Vec::new() };
        let Some(path) = models.chosen() else { return Vec::new() };
        let Some(model) = ModelFile::read(&path) else { return Vec::new() };
        let (machine, chosen) = (models.machine(), models.context(&path));
        let mark = |on: bool| if on { "● " } else { "" };
        let automatic = machine.plan(&model);
        let first = Item {
            label: format!("{}{}", mark(chosen.is_none()), t().automatic),
            detail: format!("{} · {}", automatic.context, models::place(automatic.place)),
            action: Action::UseContext(None),
        };
        let mut sizes: Vec<usize> = [4096, 8192, 16384, 24576, 32768, 49152, 65536, 131_072].into();
        sizes.extend(chosen);
        sizes.extend(written);
        sizes.retain(|size| *size <= model.context);
        sizes.sort_unstable();
        sizes.dedup();
        let item = |size: usize| {
            let place = machine.plan_for(&model, size).place;
            (place != Place::TooBig).then(|| Item {
                label: format!("{}{size} tokens", mark(chosen == Some(size))),
                detail: models::place(place).into(),
                action: Action::UseContext(Some(size)),
            })
        };
        [first].into_iter().chain(sizes.into_iter().filter_map(item)).collect()
    }

    /// Once is enough: choosing and downloading models come one after the other.
    fn tell_no_server(&mut self) {
        if !self.told_no_server {
            self.told_no_server = true;
            self.add(Block::Note(t().no_server.into()));
        }
    }

    fn use_model(&mut self, path: &Path) {
        let Some(models) = self.info.models.clone() else { return };
        let Some(model) = ModelFile::read(path) else { return self.tell(t().file_not_found) };
        let machine = models.machine();
        let plan = machine.plan(&model);
        if plan.place == Place::TooBig {
            let needed = Machine::needed(model.size, model.cache, plan.context);
            return self.tell((t().does_not_fit)(&models::file_size(needed)));
        }
        if let Err(error) = models.choose(path) {
            self.tell((t().not_saved)(&error.to_string()));
        } else {
            let context = models.options().map_or(plan.context, |options| options.context);
            self.tell((t().model_chosen)(&model.name(), context));
        }
        self.context = None;
        if !machine.server {
            self.tell_no_server();
        }
    }

    /// The download of a model ended.
    pub fn downloaded(&mut self, model: &Suggestion, result: Result<PathBuf, Problem>) {
        let Some(models) = self.info.models.clone() else { return };
        match result {
            // Whoever had no model was waiting for this one.
            Ok(path) if models.chosen().is_none() => self.use_model(&path),
            Ok(_) => self.add(Block::Note((t().model_arrived)(model.name))),
            Err(Problem::Stopped) => self.tell(t().download_stopped),
            Err(problem) => {
                let folder = projects::shown(&models.home(model));
                self.add(Block::Error(models::explain(&problem, model, &folder)));
            }
        }
    }

    /// The messages of the person: place in `entries` and text.
    pub fn messages(&self) -> impl Iterator<Item = (usize, &str)> {
        self.entries.iter().enumerate().filter_map(|(index, entry)| match &entry.block {
            Block::User(text) => Some((index, text.as_str())),
            _ => None,
        })
    }

    pub fn last_message(&self) -> Option<&str> {
        self.messages().last().map(|(_, text)| text)
    }

    /// Which of the person's messages this entry is.
    pub fn message_at(&self, entry: usize) -> Option<usize> {
        self.messages().position(|(index, _)| index == entry)
    }

    /// `None` in conversations from before Kern kept the time.
    fn moment(&self, message: usize) -> Option<Moment> {
        let time = self.asked.get(message)?.time;
        (time > 0).then_some(Moment { conversation: self.session.as_ref()?.id, time })
    }

    /// When a message was sent, in milliseconds since 1970; zero when it is not known.
    pub fn asked_at(&self, message: usize) -> u64 {
        self.asked.get(message).map_or(0, |asked| asked.time)
    }

    /// The files that change when the project goes back to before a message.
    pub fn changed_from(&self, message: usize) -> Result<Vec<String>, String> {
        let journal = Journal::open(&self.info.data, &self.workspace);
        self.moment(message).map_or(Ok(Vec::new()), |since| journal.changed_since(since))
    }

    fn offer_to_go_back(&mut self, message: usize) {
        if self.messages().nth(message).is_none() {
            return;
        }
        let files = self.changed_from(message).unwrap_or_else(|error| {
            self.tell((t().undo_failed)(&error));
            Vec::new()
        });
        let item = |label: &str, detail: &str, talk: bool, files: bool| Item {
            label: label.into(),
            detail: detail.into(),
            action: Action::Back { message, talk, files },
        };
        let mut items = vec![item(t().back_talk, t().back_talk_about, true, false)];
        if !files.is_empty() {
            let names = short(&files.join(", "), 40);
            items.insert(0, item(t().back_both, &names, true, true));
            items.push(item(t().back_files, &names, false, true));
        }
        self.picker = Some(Picker::new(Kind::Back, items));
    }

    /// Takes the conversation back to before a message, which returns to the box.
    fn forget_from(&mut self, message: usize) {
        let Some((index, text)) = self.messages().nth(message).map(|(index, text)| (index, text.to_string())) else {
            return;
        };
        self.asked.truncate(message);
        let kept = self.asked.iter().filter(|asked| asked.answered).count();
        let mut turns = Vec::new();
        if let Some(session) = &mut self.session {
            session.turns.truncate(kept);
            session.asked.truncate(kept);
            turns.clone_from(&session.turns);
            // It may have never been saved, when no message was answered.
            let saved = if kept > 0 { self.store.save(session) } else { self.store.delete(session.id).or(Ok(())) };
            if let Err(error) = saved {
                self.tell((t().not_saved)(&error.to_string()));
            }
        }
        if message == 0 {
            self.leave_conversation();
        } else {
            self.entries.truncate(index);
            (self.streaming, self.context, self.scroll) = (None, None, 0);
            self.sessions = self.store.list();
        }
        self.send(Job::History(turns));
        self.editor.insert(&text);
    }

    /// Reads the saved conversations again, after one was renamed or deleted.
    pub fn read_sessions(&mut self) {
        self.sessions = self.store.list();
        let Some(id) = self.conversation() else { return };
        match self.sessions.iter().find(|session| session.id == id) {
            Some(saved) => {
                let title = saved.title.clone();
                self.session.as_mut().unwrap().title = title;
            }
            None => {
                self.leave_conversation();
                self.send(Job::History(Vec::new()));
            }
        }
    }

    /// Tells the model about files that it still thinks are as it left them.
    fn say_undone(&mut self, report: &UndoReport) {
        let files: Vec<&str> = report.restored.iter().chain(&report.deleted).map(String::as_str).collect();
        self.ran.push(format!("(I undid your changes to {}: read them again before editing)", files.join(", ")));
    }

    fn undone(&mut self, result: Result<Option<UndoReport>, String>) {
        self.work = Work::Idle;
        if let Ok(Some(report)) = &result {
            self.say_undone(report);
        }
        self.add(match result {
            Ok(None) => Block::Note(t().nothing_to_undo.into()),
            Ok(Some(report)) => {
                let mut text = (t().undone)(&report.label);
                report.restored.iter().for_each(|file| text += &format!("\n{}", (t().restored)(file)));
                report.deleted.iter().for_each(|file| text += &format!("\n{}", (t().deleted)(file)));
                Block::Note(text)
            }
            Err(error) => Block::Error((t().undo_failed)(&error)),
        });
    }

    fn leave_conversation(&mut self) {
        self.entries.clear();
        self.asked.clear();
        self.session = None;
        self.streaming = None;
        self.context = None;
        self.scroll = 0;
        self.home_choice = 0;
        self.work = Work::Idle;
        self.ran.clear();
        self.shells.drain(..).for_each(|(_, shell, _)| shell.cancel());
        let mut rules = self.rules.lock().unwrap();
        rules.commands.clear();
        rules.internet.clear();
        rules.tools.clear();
        drop(rules);
        self.sessions = self.store.list();
    }

    pub fn open(&mut self, id: u64) {
        let Some(session) = self.sessions.iter().find(|session| session.id == id).cloned() else { return };
        self.leave_conversation();
        for Exchange { question, answer, .. } in &session.turns {
            self.add(Block::User(said(question).into()));
            self.add(Block::Answer(answer.clone()));
        }
        let time = |index: usize| session.asked.get(index).copied().unwrap_or(0);
        self.asked = (0..session.turns.len()).map(|index| Asked { time: time(index), answered: true }).collect();
        self.send(Job::History(session.turns.clone()));
        self.session = Some(session);
    }

    // ---------------------------------------------------------------- news from the agent

    pub fn receive(&mut self, news: News) {
        match news {
            News::Agent(event) => self.event(event),
            News::InLine => self.doing(Activity::Waiting, t().in_line),
            News::Git(state) => {
                self.star_since = Instant::now();
                self.git = Some(state);
            }
            News::Approve { request, score, reply } => {
                if self.cancel.is_cancelled() {
                    return; // dropping `reply` answers no
                }
                let argv = match &request {
                    Approval::Command { command } | Approval::Verify { command, .. } => command_words(command).ok(),
                    _ => None,
                };
                let risky = argv.as_ref().is_some_and(|argv| needs_person(argv, &self.workspace));
                let note = match argv.filter(|_| self.info.sandbox).map(|argv| reach(&argv)) {
                    Some(Reach::Project) if !self.info.internet.load(Ordering::Relaxed) => t().inside_project,
                    Some(Reach::Project | Reach::Internet) => t().inside_internet,
                    Some(Reach::Computer) => t().outside_sandbox,
                    None if risky => t().risky,
                    None => "",
                };
                self.picker = None;
                // The question shows the change itself, so once is enough.
                if let Some(entry) = self.running()
                    && let Block::Step { draft, .. } = &mut entry.block
                {
                    (*draft, entry.lines) = (None, None);
                }
                self.question = Some(Question {
                    request,
                    risky,
                    note,
                    score,
                    reply,
                    since: Instant::now(),
                    explaining: false,
                    scroll: 0,
                    hidden: 0,
                    leaning: None,
                });
            }
            News::Judging => self.doing(Activity::Thinking, t().judging),
            News::Scored(score) => {
                self.doing(Activity::Running, t().running_command);
                if let Some(entry) = self.running()
                    && let Block::Step { target, .. } = &mut entry.block
                {
                    *target += &format!(" · {}", (t().score)(score.into()));
                    entry.lines = None;
                }
            }
            News::Applied { diff: applied } => {
                if let Some(entry) = self.running()
                    && let Block::Step { diff, draft, .. } = &mut entry.block
                {
                    entry.open = applied.lines().count() <= SHORT_DIFF;
                    (*diff, *draft) = (Some(applied), None);
                    entry.lines = None;
                }
            }
            News::Answered { result, history, files, failed } => {
                self.look();
                self.answered(result, history, &files, failed);
            }
            News::Undone(result) => {
                self.look();
                self.undone(result);
            }
            News::WentBack { result, message } => {
                self.look();
                match (message, result) {
                    (Some(message), Ok(report)) => {
                        self.work = Work::Idle;
                        self.forget_from(message);
                        self.tell((t().went_back)(
                            report.map_or(0, |report| report.restored.len() + report.deleted.len()),
                        ));
                    }
                    (_, result) => self.undone(result),
                }
            }
            News::Tested(result) => {
                self.work = Work::Idle;
                match result {
                    Some(result) => {
                        let state = if result.ok { StepState::Done } else { StepState::Failed };
                        self.finish_step(state, how_it_went(&result));
                        if !result.ok {
                            self.add(Block::Note(result.output));
                        }
                    }
                    None => self.finish_step(StepState::Denied, t().no_tests),
                }
            }
            News::Ran { id, output, end } => self.ran(id, output, end),
            News::Compacted(changed) => {
                self.work = Work::Idle;
                self.tell(if changed { t().shortened } else { t().nothing_to_shorten });
            }
        }
    }

    fn event(&mut self, event: Event) {
        match event {
            Event::Thinking { context_used, context_window } => {
                self.context = Some((context_used, context_window));
                self.streaming = None;
                self.close_thought();
                // Calls that never started belong to a reply that broke.
                self.entries.retain(|entry| !is_draft(entry, None));
                (self.pace.tokens, self.pace.first, self.pace.read) = (0, None, None);
                self.doing(Activity::Thinking, t().thinking);
            }
            Event::Read(share) => self.pace.read = Some(share),
            Event::Thought(text) => {
                self.count();
                self.doing(Activity::Thinking, t().thinking);
                if let Some(entry) = self.entries.last_mut()
                    && let Block::Thought { text: before, took: None, .. } = &mut entry.block
                {
                    before.push_str(&text);
                    entry.lines = None;
                } else if !text.trim().is_empty() {
                    self.add(Block::Thought { text: text.trim_start().into(), since: Instant::now(), took: None });
                }
            }
            Event::Drafting { call, name, field, text } => self.draft(call, &name, &field, &text),
            Event::Text(text) => {
                self.count();
                self.close_thought();
                self.doing(Activity::Answering, t().writing);
                if let Some(index) = self.streaming
                    && let Block::Answer(answer) = &mut self.entries[index].block
                {
                    answer.push_str(&text);
                    self.entries[index].lines = None;
                } else if !text.trim().is_empty() {
                    self.streaming = Some(self.entries.len());
                    self.add(Block::Answer(text.trim_start().into()));
                }
            }
            Event::TextReplaced(text) => {
                let place = self.streaming.take().inspect(|&index| {
                    self.entries.remove(index);
                });
                if !text.trim().is_empty() {
                    let entry = Entry { block: Block::Answer(text), lines: None, open: true };
                    self.entries.insert(place.unwrap_or(self.entries.len()), entry);
                }
            }
            Event::ToolStarted { name, target } => {
                self.close_thought();
                let (activity, what) = doing(&name);
                self.doing(activity, what);
                // The calls start in the order in which they were written.
                let entry = self.entries.iter_mut().find(|entry| is_draft(entry, Some(&name)));
                if let Some(entry) = entry
                    && let Block::Step { target: shown, state, .. } = &mut entry.block
                {
                    (*shown, *state) = (target, StepState::Running);
                    entry.lines = None;
                } else {
                    self.step(&name, &target);
                }
            }
            Event::ToolFinished { status, summary, .. } => match status {
                Status::Done => {
                    self.look();
                    self.finish_step(StepState::Done, &describe(&summary));
                }
                Status::Denied => self.finish_step(StepState::Denied, t().not_allowed),
                // The reason is written for the model, which reads it and tries again.
                Status::Failed if summary == Summary::CutOff => self.finish_step(StepState::Failed, t().call_cut),
                Status::Failed => self.finish_step(StepState::Failed, t().did_not_work),
            },
            Event::VerifyStarted { builds } => {
                self.doing(Activity::Testing, if builds { t().compiling } else { t().running_tests });
                self.step(if builds { "build" } else { "verify" }, "");
            }
            Event::VerifyFinished(result) => {
                let state = if result.ok { StepState::Done } else { StepState::Failed };
                self.finish_step(state, how_it_went(&result));
            }
            Event::VerifySkipped => self.finish_step(StepState::Denied, t().did_not_run),
            Event::ExtraFailed { name, error } => self.add(Block::Note((t().extra_failed)(&name, &error))),
            Event::Compacted { .. } => self.tell(t().context_was_full),
        }
    }

    fn look(&self) {
        let _ = self.info.look.send(());
    }

    fn doing(&mut self, activity: Activity, now: &'static str) {
        self.activity(activity);
        if let Work::Busy { what, .. } = &mut self.work {
            *what = now;
        }
    }

    /// The server sends about one token at a time.
    fn count(&mut self) {
        self.pace.tokens += 1;
        self.pace.first.get_or_insert_with(Instant::now);
    }

    /// The thinking ended, so it gives its place to what matters.
    fn close_thought(&mut self) {
        for entry in self.entries.iter_mut().rev().take(3) {
            if let Block::Thought { since, took: took @ None, .. } = &mut entry.block {
                *took = Some(since.elapsed());
                (entry.lines, entry.open) = (None, false);
            }
        }
    }

    /// Shows a call while the model writes it.
    fn draft(&mut self, call: usize, name: &str, field: &str, more: &str) {
        self.count();
        self.close_thought();
        let (activity, what) = doing(name);
        self.doing(activity, if activity == Activity::Coding { t().writing } else { what });
        let this = |entry: &Entry| {
            let Block::Step { draft: Some(draft), .. } = &entry.block else { return false };
            is_draft(entry, None) && draft.call == call
        };
        if !self.entries.iter().any(this) {
            self.step(name, "");
            if let Some(Entry { block: Block::Step { state, draft, .. }, .. }) = self.entries.last_mut() {
                (*state, *draft) = (StepState::Drafting, Some(Draft { call, ..Draft::default() }));
            }
        }
        if let Some(entry) = self.entries.iter_mut().find(|entry| this(entry))
            && let Block::Step { target, draft: Some(draft), .. } = &mut entry.block
        {
            match field {
                "path" | "command" | "pattern" | "message" | "action" => target.push_str(more),
                "content" | "new_text" => draft.new.push_str(more),
                "old_text" => draft.old.push_str(more),
                _ => {}
            }
            entry.lines = None;
        }
    }

    /// The step that the agent is taking.
    fn running(&mut self) -> Option<&mut Entry> {
        let running = |entry: &&mut Entry| matches!(entry.block, Block::Step { state: StepState::Running, .. });
        self.entries.iter_mut().rev().find(running)
    }

    fn ran(&mut self, which: u64, now: String, end: Option<Ended>) {
        let running = |entry: &&mut Entry| matches!(entry.block, Block::Shell { id, .. } if id == which);
        // The person may have started another conversation meanwhile.
        let Some(entry) = self.entries.iter_mut().rev().find(running) else { return };
        let Block::Shell { command, output, state, summary, .. } = &mut entry.block else { return };
        *output = now;
        entry.lines = None;
        let Some(end) = end else { return };
        let place = self.shells.iter().position(|(id, ..)| *id == which);
        let stopped = place.is_some_and(|place| self.shells.remove(place).1.is_cancelled());
        (*state, *summary) = match end {
            _ if stopped => (StepState::Denied, t().interrupted.into()),
            Ended::Code(Some(0)) => (StepState::Done, String::new()),
            Ended::Code(Some(code)) => (StepState::Failed, (t().exit_code)(code)),
            Ended::Code(None) => (StepState::Failed, t().interrupted.into()),
            Ended::TimedOut => (StepState::Failed, t().timed_out.into()),
            Ended::Failed(error) => (StepState::Failed, error),
        };
        entry.open = output.lines().count() <= SHORT_OUTPUT;
        let how = if summary.is_empty() { "exit code 0" } else { summary };
        let printed = kern_tools::shorten(output, RAN_OUTPUT);
        self.ran.push(format!("$ {command}\n{printed}\n({how})"));
        // The latest ones say how things are now.
        self.ran.drain(..self.ran.len().saturating_sub(3));
        self.look();
    }

    fn step(&mut self, name: &str, target: &str) {
        self.add(Block::Step {
            name: name.into(),
            target: target.into(),
            state: StepState::Running,
            summary: String::new(),
            diff: None,
            draft: None,
        });
    }

    fn finish_step(&mut self, end: StepState, text: &str) {
        if let Some(entry) = self.running()
            && let Block::Step { state, summary, draft, .. } = &mut entry.block
        {
            (*state, *summary, *draft) = (end, text.into(), None);
            entry.lines = None;
        }
    }

    fn answered(
        &mut self,
        result: Result<Answer, Error>,
        history: Vec<Exchange>,
        files: &[String],
        failed: Option<Verification>,
    ) {
        self.question = None;
        self.work = Work::Idle;
        self.close_thought();
        self.finish_step(StepState::Denied, t().interrupted);
        for entry in self.entries.iter_mut().filter(|entry| is_draft(entry, None)) {
            if let Block::Step { state, summary, draft, .. } = &mut entry.block {
                (*state, *summary, *draft) = (StepState::Denied, t().interrupted.into(), None);
                entry.lines = None;
            }
        }
        match result {
            Ok(answer) => {
                let note = match answer.stop {
                    Stop::Finished => None,
                    Stop::RoundLimit => Some(t().round_limit),
                    Stop::Repeating => Some(t().repeating),
                    Stop::Refused => Some(t().refused_a_lot),
                    Stop::NothingDone => Some(t().nothing_done),
                    Stop::NotTested => Some(t().not_tested),
                    Stop::CutOff => Some(t().cut_off),
                };
                if let Some(note) = note {
                    self.add(Block::Note(note.into()));
                }
                if let Some(check) = failed {
                    let note = if check.builds { t().does_not_compile } else { t().tests_still_fail };
                    self.add(Block::Note(note.into()));
                }
                self.save(history);
            }
            Err(Error::Cancelled) => {
                let note = if files.is_empty() { t().stopped } else { t().stopped_with_changes };
                self.add(Block::Note(note.into()));
                // What was waiting goes back to the box, since the person changed their mind.
                if let Some(text) = self.queued.take() {
                    self.editor.insert(&text);
                }
            }
            Err(error) => {
                self.work = Work::Failed;
                self.add(Block::Error(explain(&error)));
            }
        }
        if let Some(text) = self.queued.take() {
            self.ask(text);
        }
    }

    fn save(&mut self, history: Vec<Exchange>) {
        let Some(session) = &mut self.session else { return };
        // The history may have been shortened to save context; the file keeps the full text.
        let Some(asked) = self.asked.last_mut() else { return };
        session.asked.resize(session.turns.len(), 0);
        session.turns.extend(history.last().cloned());
        session.asked.push(asked.time);
        asked.answered = true;
        session.updated = now();
        if let Err(error) = self.store.save(session) {
            self.tell((t().not_saved)(&error.to_string()));
        }
        self.sessions = self.store.list();
    }
}

/// Whether the model has not finished writing this call, of any tool or of one.
fn is_draft(entry: &Entry, tool: Option<&str>) -> bool {
    matches!(&entry.block, Block::Step { state: StepState::Drafting, name, .. } if tool.is_none_or(|tool| tool == name))
}

/// What using a tool is like, and its plain name.
fn doing(tool: &str) -> (Activity, &'static str) {
    match tool {
        "write_file" | "edit_file" => (Activity::Coding, t().working),
        "list_files" | "search_files" | "read_file" | "git" => (Activity::Looking, t().working),
        "run_command" => (Activity::Running, t().running_command),
        "verify" => (Activity::Testing, t().running_tests),
        "use_extra" | "load_extra" => (Activity::Outside, t().working),
        _ => (Activity::Coding, t().working),
    }
}

/// What a tool did, in words.
pub fn step_name(name: &str, state: StepState) -> String {
    let Some((_, [doing, done, not_done])) = t().steps.iter().find(|(tool, _)| *tool == name) else {
        return name.into(); // from outside Kern
    };
    match state {
        StepState::Drafting | StepState::Running => doing,
        StepState::Done => done,
        // "Edited" would be a lie when the edit was refused.
        StepState::Denied | StepState::Failed => not_done,
    }
    .to_string()
}

/// The ways of talking, what the person knows and, last, what they wrote.
fn persona_items(now: &Persona, written: &str) -> Vec<Item> {
    let texts = &t().persona;
    let item = |name: &str, detail: &str, persona: Persona| {
        let mark = if persona == *now { "● " } else { "" };
        Item { label: format!("{mark}{name}"), detail: detail.into(), action: Action::SetPersona(persona) }
    };
    let voice = |(voice, name): (&Voice, &&str)| item(name, texts.voice, Persona { voice: *voice, ..now.clone() });
    let knows = |(knows, name): (&Knows, &&str)| item(name, texts.knows, Persona { knows: *knows, ..now.clone() });
    let mut items: Vec<Item> = Voice::ALL.iter().zip(&texts.voices).map(voice).collect();
    items.extend(Knows::ALL.iter().zip(&texts.levels).map(knows));
    let written = written.trim();
    if !written.is_empty() {
        let action = Action::SetPersona(Persona { words: written.chars().take(LONGEST).collect(), ..now.clone() });
        items.push(Item { label: written.into(), detail: texts.use_words.into(), action });
    } else if !now.words.is_empty() {
        let action = Action::SetPersona(Persona { words: String::new(), ..now.clone() });
        items.push(Item { label: format!("● {}", now.words), detail: texts.forget_words.into(), action });
    }
    items
}

/// What the tests, or the compiler, said.
pub fn how_it_went(check: &Verification) -> &'static str {
    match (check.builds, check.ok) {
        (true, true) => t().compiled,
        (true, false) => t().not_compiled,
        (false, true) => t().passed,
        (false, false) => t().failed,
    }
}

/// How many messages of other days the arrow up brings back.
const REMEMBERED: usize = 200;

/// What the person wrote in the saved conversations of this project, the newest last.
fn sent_before(sessions: &[Session]) -> Vec<String> {
    let mut sent: Vec<(u64, &str)> = sessions
        .iter()
        .flat_map(|session| {
            let time = |index: usize| session.asked.get(index).copied().unwrap_or(session.id);
            session.turns.iter().enumerate().map(move |(index, turn)| (time(index), said(&turn.question)))
        })
        .collect();
    sent.sort_by_key(|(time, _)| *time);
    sent.drain(..sent.len().saturating_sub(REMEMBERED));
    sent.into_iter().map(|(_, text)| text.trim().to_string()).collect()
}

/// A question without what the person had run before it.
fn said(question: &str) -> &str {
    question.split(RAN).next().unwrap_or_default()
}

/// The models of this computer, then the ones worth getting.
fn model_items(models: &Models) -> Vec<Item> {
    let (found, chosen) = (models.find(), models.chosen());
    let recommended = |yes: bool| if yes { format!(" · {}", t().recommended) } else { String::new() };
    let mut items: Vec<Item> = found
        .iter()
        .map(|item| {
            let mark = if chosen.as_ref() == Some(&item.model.path) { "● " } else { "" };
            let size = models::file_size(item.model.size);
            Item {
                label: format!("{mark}{}", item.model.name()),
                detail: format!("{size} · {}{}", models::place(item.place), recommended(item.recommended)),
                action: Action::UseModel(item.model.path.clone()),
            }
        })
        .collect();
    let best = models::recommend(models.machine());
    let coming = models.downloading();
    if coming.is_some() || !found.iter().any(|item| item.recommended) {
        let size = models::file_size(best.bytes);
        let (label, detail, action) = match (coming, models.already(best) * 100 / best.bytes) {
            (Some((model, _)), _) => ((t().stop_model)(model.name), t().stop_keeps.into(), Action::StopModel),
            (None, 0) => {
                let detail = format!("{size} · {}{}", t().not_here, recommended(true));
                ((t().get_model)(best.name), detail, Action::GetModel(best))
            }
            (None, percent) => {
                let detail = format!("{}{}", (t().already_here)(percent, &size), recommended(true));
                ((t().resume_model)(best.name), detail, Action::GetModel(best))
            }
        };
        let get = Item { label, detail, action };
        // Whoever already has one that fits can start with it.
        items.insert(found.iter().filter(|item| item.place < Place::Tight).count(), get);
    }
    items.push(Item { label: t().other_folder.into(), detail: String::new(), action: Action::FindModelFolder });
    items
}

fn short(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit { text.into() } else { text.chars().take(limit - 1).chain(['…']).collect() }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{self, Receiver};
    use std::thread;

    use super::super::tabs::{Mark, Signal};
    use super::super::{Clock, view};
    use super::*;
    use crate::config::Config;

    fn app() -> (tempfile::TempDir, App, Receiver<Job>) {
        let folder = tempfile::tempdir().unwrap();
        let workspace = Workspace::new(folder.path()).unwrap();
        let info = Info {
            project: "loja".into(),
            root: folder.path().into(),
            look: mpsc::channel().0,
            news: mpsc::channel().0,
            thinking: Dial::default(),
            limited: Arc::new(AtomicBool::new(true)),
            persona: Arc::default(),
            internet: Arc::default(),
            abilities: Arc::new(|| None),
            sandbox: false,
            extras: Arc::new(Catalog::new(&Config::default(), folder.path(), Vec::new())),
            about: Arc::new(Default::default),
            data: folder.path().into(),
            models: None,
        };
        let store = Store::open(folder.path(), &workspace);
        let (jobs, received) = mpsc::channel();
        (folder, App::new(info, workspace, store, Arc::default(), jobs), received)
    }

    fn press(app: &mut App, keys: &str) {
        for letter in keys.chars() {
            let code = if letter == '\n' { KeyCode::Enter } else { KeyCode::Char(letter) };
            app.key(KeyEvent::new(code, KeyModifiers::NONE));
        }
    }

    /// Lets the key that was pressed become an answer.
    fn decide(app: &mut App) {
        thread::sleep(DECIDED);
        app.tick();
    }

    #[test]
    fn a_letter_meant_for_the_message_never_approves_an_edit() {
        let (_folder, mut app, _jobs) = app();
        press(&mut app, "corrige\n");
        press(&mut app, "mai");
        let (reply, answer) = mpsc::channel();
        let request = Approval::Write { path: "a.py".into(), diff: String::new(), new_file: false };
        app.receive(News::Approve { request, score: None, reply });
        press(&mut app, "y");
        assert!(answer.try_recv().is_err());
        thread::sleep(TYPING);
        press(&mut app, "y");
        decide(&mut app);
        assert_eq!(answer.try_recv(), Ok(Decision::Yes));
        assert_eq!(app.editor.text(), "mai");
    }

    #[test]
    fn a_word_or_a_shortcut_never_answers_a_question() {
        let (_folder, mut app, _jobs) = app();
        press(&mut app, "corrige\n");
        thread::sleep(TYPING);
        let (reply, answer) = mpsc::channel();
        let request = Approval::Write { path: "a.py".into(), diff: String::new(), new_file: false };
        app.receive(News::Approve { request, score: None, reply });
        for letter in ['a', 'y', 'n'] {
            app.key(KeyEvent::new(KeyCode::Char(letter), KeyModifiers::CONTROL));
            app.key(KeyEvent::new(KeyCode::Char(letter), KeyModifiers::ALT));
        }
        press(&mut app, "many");
        assert!(answer.try_recv().is_err() && !app.rules.lock().unwrap().all_edits);
        thread::sleep(TYPING);
        press(&mut app, "n");
        decide(&mut app);
        assert_eq!(answer.try_recv(), Ok(false.into()));
    }

    #[test]
    fn a_message_that_starts_with_the_letter_of_an_answer_is_not_one() {
        for (keys, expected) in [
            ("yet another", None),
            ("also", None),
            ("n", Some(false.into())),
            ("yy", Some(Decision::Yes)),
            ("y\n", Some(Decision::Yes)),
        ] {
            let (_folder, mut app, _jobs) = app();
            press(&mut app, "corrige\n");
            thread::sleep(TYPING);
            let (reply, answer) = mpsc::channel();
            let request = Approval::Command { command: "make".into() };
            app.receive(News::Approve { request, score: None, reply });
            press(&mut app, keys);
            decide(&mut app);
            assert_eq!(answer.try_recv().ok(), expected, "{keys}");
        }
    }

    #[test]
    fn the_answers_fit_in_a_narrow_window() {
        let (_folder, mut app, _jobs) = app();
        press(&mut app, "corrige\n");
        let request = Approval::Command { command: "make".into() };
        app.receive(News::Approve { request, score: None, reply: mpsc::channel().0 });
        for width in [40, 50, 60, 80, 120] {
            let screen = draw_at(&mut app, width);
            let line = screen.lines().find(|line| line.contains(" Y ")).unwrap();
            let answers: Vec<_> = app.hits.iter().filter(|(_, hit)| matches!(hit, Hit::Answer(_))).collect();
            assert!(line.contains(" A ") && line.contains(" N ") && line.ends_with('│'), "{width}: {line}");
            assert!(line.contains("Refuse"), "{width}: {line}");
            assert!(answers.len() >= 3 && answers.iter().all(|(place, _)| place.width > 4 && place.right() < width));
        }
    }

    #[test]
    fn insisting_on_stopping_does_not_close_kern_nor_lose_a_message() {
        let (_folder, mut app, _jobs) = app();
        let stop = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        press(&mut app, "um\ndois\n");
        app.key(stop);
        app.receive(News::Answered {
            result: Err(Error::Cancelled),
            history: Vec::new(),
            files: Vec::new(),
            failed: None,
        });
        app.key(stop);
        assert_eq!(app.editor.text(), "dois");
        assert!(app.wish.is_none());
        thread::sleep(INSISTING);
        app.key(stop);
        app.key(stop);
        assert!(matches!(app.wish, Some(Wish::Close)));
    }

    #[test]
    fn the_arrow_up_brings_back_messages_of_other_days() {
        let (_folder, app, _jobs) = app();
        let session = |id, asked: &[u64], turns: &[&str]| Session {
            id,
            asked: asked.to_vec(),
            turns: turns.iter().map(|text| Exchange::new(*text, "ok")).collect(),
            ..Session::new("x")
        };
        app.store.save(&session(1, &[10, 40], &["um", "quatro"])).unwrap();
        app.store.save(&session(2, &[20, 30], &["dois", &format!("três{RAN}$ ls")])).unwrap();
        let App { info, workspace, store, rules, jobs, .. } = app;
        let mut app = App::new(info, workspace, store, rules, jobs);
        let mut arrow = |code| {
            app.key(KeyEvent::new(code, KeyModifiers::NONE));
            app.editor.text().to_string()
        };
        assert_eq!(arrow(KeyCode::Down), "", "it goes through the conversations of the opening screen");
        assert_eq!(arrow(KeyCode::Up), "");
        assert_eq!([0; 5].map(|_| arrow(KeyCode::Up)), ["quatro", "três", "dois", "um", "um"]);
        assert_eq!(arrow(KeyCode::Down), "dois");
    }

    #[test]
    fn a_whole_command_opens_itself() {
        let (_folder, mut app, _jobs) = app();
        for ((action, _), (_, slash)) in COMMANDS.iter().zip(t().commands) {
            press(&mut app, slash);
            assert_eq!(app.picker.take().unwrap().chosen().as_ref(), Some(action), "{slash}");
        }
    }

    #[test]
    fn a_saved_request_is_a_command() {
        let (folder, mut app, jobs) = app();
        let place = folder.path().join(".kern/commands");
        std::fs::create_dir_all(&place).unwrap();
        std::fs::write(place.join("zelar.md"), "Tira o que sobra").unwrap();
        std::fs::write(place.join("olhar.md"), "Olha $ARGUMENTS com calma").unwrap();
        press(&mut app, "/zelar\n");
        assert!(matches!(jobs.try_recv(), Ok(Job::Ask { text, .. }) if text == "Tira o que sobra"));
        // While the model works, it waits like any message.
        press(&mut app, "/olhar\n");
        assert_eq!(app.editor.text(), "/olhar ");
        press(&mut app, "a.py\n");
        assert_eq!(app.queued.as_deref(), Some("Olha a.py com calma"));
    }

    #[test]
    fn the_notes_of_the_project_go_where_they_already_are() {
        let (folder, mut app, jobs) = app();
        std::fs::write(folder.path().join("AGENTS.md"), "x").unwrap();
        press(&mut app, "/init\n");
        assert!(matches!(jobs.try_recv(), Ok(Job::Ask { text, .. }) if text.contains("AGENTS.md")));
    }

    #[test]
    fn a_message_sent_while_busy_waits_for_its_turn() {
        let (_folder, mut app, jobs) = app();
        press(&mut app, "um\ndois\n");
        assert!(matches!(jobs.try_recv(), Ok(Job::Ask { text, .. }) if text == "um"));
        assert!(jobs.try_recv().is_err());
        let result = Ok(Answer { text: "oi".into(), stop: Stop::Finished });
        let history = vec![Exchange::new("um", "oi")];
        app.receive(News::Answered { result, history, files: Vec::new(), failed: None });
        assert!(matches!(jobs.try_recv(), Ok(Job::Ask { text, .. }) if text == "dois"));
        assert_eq!(app.store.list()[0].turns.len(), 1);
    }

    fn mouse(app: &mut App, kind: MouseEventKind, column: u16, row: u16) {
        app.mouse(MouseEvent { kind, column, row, modifiers: KeyModifiers::NONE });
    }

    /// Draws the screen as it would be, and returns its text.
    fn draw(app: &mut App) -> String {
        draw_at(app, 80)
    }

    fn draw_at(app: &mut App, width: u16) -> String {
        let backend = ratatui::backend::TestBackend::new(width, 30);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        let mark = Mark { name: "loja".into(), signal: Signal::Quiet, twinkle: None };
        terminal.draw(|frame| view::draw(frame, app, &[mark], 0, Clock::default())).unwrap();
        let buffer = terminal.backend().buffer();
        let row = |y| (0..width).map(|x| buffer[(x, y)].symbol()).collect::<String>();
        (0..30).map(|y| row(y).trim_end().to_string() + "\n").collect()
    }

    /// Where a text is on the screen.
    fn find(screen: &str, text: &str) -> (u16, u16) {
        let (y, line) = screen.lines().enumerate().find(|(_, line)| line.contains(text)).expect(text);
        (line[..line.find(text).unwrap()].chars().count() as u16, y as u16)
    }

    #[test]
    fn dragging_selects_and_copies_while_a_click_still_clicks() {
        let (_folder, mut app, _jobs) = app();
        app.add(Block::Answer("primeira linha\n\nsegunda ação aqui".into()));
        let screen = draw(&mut app);
        let ((x, y), (x2, y2)) = (find(&screen, "linha"), find(&screen, "aqui"));
        mouse(&mut app, MouseEventKind::Down(MouseButton::Left), x, y);
        mouse(&mut app, MouseEventKind::Drag(MouseButton::Left), x2 - 2, y2);
        mouse(&mut app, MouseEventKind::Up(MouseButton::Left), x2 - 2, y2);
        draw(&mut app);
        assert_eq!(app.copied.take().unwrap(), "linha\n\nsegunda ação");
        // Two clicks in the same place take the word.
        for _ in 0..2 {
            mouse(&mut app, MouseEventKind::Down(MouseButton::Left), x2 + 1, y2);
            mouse(&mut app, MouseEventKind::Up(MouseButton::Left), x2 + 1, y2);
        }
        draw(&mut app);
        assert_eq!(app.copied.take().unwrap(), "aqui");
        // Ctrl+C with a selection copies and stops nothing.
        app.key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        assert_eq!((app.copied.take().as_deref(), &app.wish, app.selection.is_none()), (Some("aqui"), &None, true));
    }

    #[test]
    fn a_selection_follows_the_conversation_when_it_scrolls() {
        let (_folder, mut app, _jobs) = app();
        app.add(Block::Answer((0..60).map(|n| format!("linha {n}\n\n")).collect()));
        let screen = draw(&mut app);
        let (x, y) = find(&screen, "linha 59");
        mouse(&mut app, MouseEventKind::Down(MouseButton::Left), x + 7, y);
        mouse(&mut app, MouseEventKind::Drag(MouseButton::Left), x, y - 1);
        for _ in 0..4 {
            mouse(&mut app, MouseEventKind::ScrollUp, x, y);
            draw(&mut app);
        }
        // Held above the edge, it goes on by itself.
        mouse(&mut app, MouseEventKind::Drag(MouseButton::Left), x, 0);
        for _ in 0..80 {
            app.tick();
        }
        mouse(&mut app, MouseEventKind::Up(MouseButton::Left), x, 0);
        draw(&mut app);
        let copied = app.copied.take().unwrap();
        assert!(copied.starts_with("linha 0\n") && copied.ends_with("linha 59"), "{copied}");
    }

    #[test]
    fn a_file_is_seen_while_it_is_written() {
        let (_folder, mut app, _jobs) = app();
        press(&mut app, "cria\n");
        let mut event = |event| app.receive(News::Agent(event));
        event(Event::Thinking { context_used: 1, context_window: 10 });
        event(Event::Thought("Preciso de um arquivo".into()));
        for (field, text) in
            [("", ""), ("path", "src/"), ("path", "a.py"), ("content", "x = 1\ny"), ("content", " = 2")]
        {
            let (name, field, text) = ("write_file".into(), field.into(), text.into());
            event(Event::Drafting { call: 0, name, field, text });
        }
        let screen = draw(&mut app);
        for text in ["src/a.py", "1 + x = 1", "2 + y = 2"] {
            assert!(screen.contains(text), "{text}\n{screen}");
        }
        assert!(!screen.contains("Preciso de um arquivo"), "the thinking closes by itself");
        app.receive(News::Agent(Event::ToolStarted { name: "write_file".into(), target: "src/a.py".into() }));
        let steps = |app: &App| app.entries.iter().filter(|e| matches!(e.block, Block::Step { .. })).count();
        assert_eq!(steps(&app), 1, "the draft becomes the step");
        // A reply that breaks takes with it what it was writing.
        let (name, field, text) = ("edit_file".into(), String::new(), String::new());
        app.receive(News::Agent(Event::Drafting { call: 1, name, field, text }));
        app.receive(News::Agent(Event::Thinking { context_used: 1, context_window: 10 }));
        assert_eq!(steps(&app), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_command_of_the_person_runs_and_reaches_the_model_with_the_next_request() {
        let (_folder, mut app, jobs) = app();
        let (news, received) = mpsc::channel();
        app.info.news = news;
        press(&mut app, "!echo oi | tr o O; exit 3\n");
        assert!(jobs.try_recv().is_err() && !app.busy(), "the model is not disturbed");
        while !app.shells.is_empty() {
            app.receive(received.recv_timeout(Duration::from_secs(5)).unwrap());
        }
        assert!(draw(&mut app).contains("Oi"));
        press(&mut app, "viu\n");
        let Ok(Job::Ask { text, ran, .. }) = jobs.try_recv() else { panic!() };
        assert_eq!(text, "viu");
        assert!(ran.contains("$ echo oi | tr o O; exit 3\nOi\n(exited with code 3)"), "{ran}");
        assert_eq!(format!("{text}{ran}").split(RAN).next(), Some("viu"));
    }

    #[cfg(unix)]
    #[test]
    fn commands_run_side_by_side_and_do_not_answer_a_question() {
        let (_folder, mut app, _jobs) = app();
        let (news, received) = mpsc::channel();
        app.info.news = news;
        let (reply, answer) = mpsc::channel();
        press(&mut app, "um rascunho");
        app.receive(News::Approve { request: Approval::Command { command: "ls".into() }, score: None, reply });
        app.question.as_mut().unwrap().since = Instant::now() - Duration::from_secs(5);
        press(&mut app, "!sleep 30; yes yes\n");
        assert!(answer.try_recv().is_err() && app.question.is_some(), "the letters of the command are not an answer");
        assert_eq!(app.editor.text(), "um rascunho");
        press(&mut app, "!echo nao\n");
        assert!(answer.try_recv().is_err() && app.shells.len() == 2);
        while app.shells.len() == 2 {
            app.receive(received.recv_timeout(Duration::from_secs(5)).unwrap());
        }
        assert_eq!(app.ran, ["$ echo nao\nnao\n(exit code 0)"]);
        assert!(app.still_running()[0].starts_with("$ sleep 30; yes yes\n"));
        press(&mut app, &t().yes_key.to_string());
        decide(&mut app);
        assert_eq!(answer.try_recv(), Ok(Decision::Yes));
        app.stop();
        while !app.shells.is_empty() {
            app.receive(received.recv_timeout(Duration::from_secs(5)).unwrap());
        }
    }

    fn answer(app: &mut App, question: &str) {
        app.editor.insert(question);
        app.submit();
        let exchange = Exchange { question: question.into(), answer: "ok".into(), ..Exchange::default() };
        let answer = Answer { text: "ok".into(), stop: Stop::Finished };
        app.receive(News::Answered { result: Ok(answer), history: vec![exchange], files: Vec::new(), failed: None });
    }

    #[test]
    fn going_back_to_a_message_forgets_it_and_gives_it_back() {
        let (_folder, mut app, jobs) = app();
        for question in ["um", "dois", "três"] {
            answer(&mut app, question);
        }
        let saved = app.conversation().unwrap();
        app.act(Action::BackTo(1));
        app.pick();
        assert_eq!(app.editor.text(), "dois");
        assert!(app.entries.iter().all(|entry| !matches!(&entry.block, Block::User(text) if text != "um")));
        let Some(Job::History(turns)) = jobs.try_iter().last() else { panic!("the model still remembers") };
        assert_eq!(turns.len(), 1);

        // What was forgotten does not come back with the saved conversation.
        app.editor.clear();
        answer(&mut app, "outro");
        assert_eq!(app.conversation(), Some(saved));
        let questions =
            |app: &App| -> Vec<String> { app.sessions[0].turns.iter().map(|turn| turn.question.clone()).collect() };
        assert_eq!(questions(&app), ["um", "outro"]);
        app.act(Action::New);
        app.act(Action::Open(saved));
        app.act(Action::Back { message: 0, talk: true, files: false });
        assert!(app.at_home() && app.sessions.is_empty());
        assert_eq!(app.editor.text(), "um");
    }

    #[test]
    fn files_go_back_with_the_conversation_or_nothing_does() {
        let (_folder, mut app, jobs) = app();
        answer(&mut app, "um");
        app.act(Action::Back { message: 0, talk: true, files: true });
        let Some(Job::Back { message: Some(0), since }) = jobs.try_iter().last() else { panic!("nobody undid it") };
        assert_eq!(Some(since.conversation), app.conversation());
        app.receive(News::WentBack { result: Err("a.txt".into()), message: Some(0) });
        assert!(app.conversation().is_some() && !app.busy());
        let report = UndoReport { label: "um".into(), restored: vec!["a.txt".into()], deleted: Vec::new() };
        app.receive(News::WentBack { result: Ok(Some(report)), message: Some(0) });
        assert!(app.at_home());
    }

    #[test]
    fn the_persona_is_picked_in_one_go_and_reaches_the_model() {
        let (_folder, mut app, _jobs) = app();
        app.act(Action::Persona);
        let pick = |app: &mut App, written: &str| {
            app.picker.as_mut().unwrap().query.clear();
            app.picker.as_mut().unwrap().write(written);
            app.suggest();
            app.pick();
        };
        pick(&mut app, "direct");
        pick(&mut app, "experienced");
        // What the person writes may have any word, also one that no item has.
        pick(&mut app, "Uso Vue no trabalho");
        let read = app.info.persona.lock().unwrap().clone();
        assert!(read.contains("Be direct") && read.contains("experienced") && read.contains("Uso Vue"), "{read}");
        let kept = |app: &App| app.picker.as_ref().unwrap().items.iter().filter(|i| i.label.starts_with('●')).count();
        assert_eq!(kept(&app), 3);
        let last = app.picker.as_ref().unwrap().items.len() - 1;
        app.picker.as_mut().unwrap().selected = last;
        app.pick();
        assert_eq!((kept(&app), Persona::load(&app.info.data).words.as_str()), (2, ""));
    }
}

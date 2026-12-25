//! Everything the screen knows, and what each key does. Drawing lives in `view`.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kern_core::{Answer, Error, Event, Exchange, Stop};
use kern_llm::{Cancel, Machine, ModelFile, Place};
use kern_tools::{
    Approval, Decision, Extra, Reach, RepositoryState, Status, Workspace, command_words, needs_person, reach,
};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position, Rect};
use ratatui::text::Line;

use super::art::Mood;
use super::editor::Editor;
use super::picker::{Item, Kind, Picker};
use super::star::{Stage, facts};
use super::worker::{Job, Level, News, Rules};
use crate::config::{self, data_folder};
use crate::download::Problem;
use crate::explain::{describe, explain};
use crate::extras::Catalog;
use crate::language::{Language, t};
use crate::models::{self, Models, Suggestion};
use crate::projects;
use crate::sessions::{Session, Store, age, now};

/// Longer changes start closed, so they do not push the conversation away.
const SHORT_DIFF: usize = 14;
/// Lines that one turn of the wheel moves.
const WHEEL: usize = 3;
/// Keys typed just before a question appears were meant for the message box.
pub const TYPING: Duration = Duration::from_millis(600);
const NOTICE: Duration = Duration::from_secs(4);
/// The opening animation rests after a while, to leave the processor alone.
const RESTLESS: Duration = Duration::from_secs(30);
/// The star moves for a while when the repository changes.
const STARLIGHT: Duration = Duration::from_secs(4);

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    New,
    Sessions,
    Plan,
    Auto,
    Undo,
    Files,
    Compact,
    Test,
    Diff,
    Status,
    /// The list of skills and servers of tools.
    Extras,
    Toggle(Extra),
    HowToAddExtras,
    /// The list of models.
    Models,
    UseModel(PathBuf),
    /// Downloads a model that is not here yet.
    GetModel(&'static Suggestion),
    StopModel,
    FindModelFolder,
    ModelFolder(PathBuf),
    /// The list of context sizes.
    Contexts,
    /// `None` lets Kern choose.
    UseContext(Option<usize>),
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
pub const COMMANDS: [(Action, &str); 18] = [
    (Action::New, "Ctrl+N"),
    (Action::Sessions, "Ctrl+O"),
    (Action::Plan, "Shift+Tab"),
    (Action::Auto, "Ctrl+P"),
    (Action::Undo, ""),
    (Action::Files, "@"),
    (Action::Test, "Ctrl+T"),
    (Action::Diff, "Ctrl+D"),
    (Action::Compact, ""),
    (Action::Projects, "Ctrl+R"),
    (Action::Reopen, ""),
    (Action::CloseTab, ""),
    (Action::Models, ""),
    (Action::Contexts, ""),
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
    /// Conversation of the opening screen.
    Recent(usize),
    /// Entry whose changes open and close.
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
    Running,
    Done,
    Denied,
    Failed,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    User(String),
    Answer(String),
    Step { name: String, target: String, state: StepState, summary: String, diff: Option<String> },
    Note(String),
    Error(String),
}

/// A block with its lines already broken for a width, since long conversations are redrawn all the time.
pub struct Entry {
    pub block: Block,
    pub lines: Option<(u16, Vec<Line<'static>>)>,
    /// Whether the changes are shown.
    pub open: bool,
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
    since: Instant,
    /// The person is writing what to do instead.
    pub explaining: bool,
    pub scroll: usize,
    /// Lines that do not fit on the screen.
    pub hidden: usize,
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
    store: Store,
    workspace: Workspace,
    jobs: Sender<Job>,
    cancel: Cancel,
    /// The answer being streamed, as an index in `entries`.
    streaming: Option<usize>,
    last_key: Instant,
}

impl App {
    pub fn new(info: Info, workspace: Workspace, store: Store, rules: Arc<Mutex<Rules>>, jobs: Sender<Job>) -> Self {
        Self {
            info,
            entries: Vec::new(),
            editor: Editor::default(),
            picker: None,
            question: None,
            work: Work::Idle,
            context: None,
            scroll: 0,
            total_lines: 0,
            hits: Vec::new(),
            anchor: None,
            planning: false,
            sessions: store.list(),
            home_choice: 0,
            queued: None,
            coming: None,
            quit: false,
            wish: None,
            git: None,
            star_since: Instant::now(),
            told_no_server: false,
            notice: None,
            rules,
            session: None,
            store,
            workspace,
            jobs,
            cancel: Cancel::default(),
            streaming: None,
            last_key: Instant::now(),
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
        // The next key may still be meant for the other tab.
        if let Some(question) = &mut self.question {
            question.since = now;
        }
        // The language may have changed since the last visit.
        self.entries.iter_mut().for_each(|entry| entry.lines = None);
        self.look();
    }

    /// Something on screen changes by itself, such as a clock or a passing notice.
    pub fn ticking(&self) -> bool {
        self.busy() || self.notice.is_some()
    }

    pub fn tick(&mut self) {
        if self.notice.is_some() && self.notice().is_none() {
            self.notice = None;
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
        self.cancel = Cancel::default();
        self.cancel.clone()
    }

    /// Stops the current task, if any.
    pub fn stop(&mut self) {
        self.cancel.cancel();
        self.question = None;
    }

    // ---------------------------------------------------------------- mouse

    /// Returns whether anything may have changed.
    pub fn mouse(&mut self, event: MouseEvent) -> bool {
        match event.kind {
            MouseEventKind::ScrollUp => self.wheel(true),
            MouseEventKind::ScrollDown => self.wheel(false),
            MouseEventKind::Down(MouseButton::Left) => {
                let place = Position::new(event.column, event.row);
                let hit = self.hits.iter().rev().find(|(area, _)| area.contains(place)).copied();
                if let Some((area, hit)) = hit {
                    self.click(hit, event.column - area.x, event.row - area.y, area.width);
                }
            }
            _ => return false,
        }
        true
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
        match &mut self.picker {
            Some(picker) => {
                picker.write(text);
                self.suggest();
            }
            None if self.question.as_ref().is_some_and(|q| !q.explaining) => {}
            None => self.editor.insert(text),
        }
    }

    pub fn key(&mut self, key: KeyEvent) {
        let typed_before = self.last_key;
        self.last_key = Instant::now();
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('c') {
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
        } else if self.question.as_ref().is_some_and(|q| !q.explaining) {
            self.key_in_question(key, typed_before);
        } else {
            self.key_in_editor(key, ctrl);
        }
    }

    /// Ctrl+C stops the smallest thing first and only leaves when there is nothing else to stop.
    fn interrupt(&mut self) {
        if self.picker.is_some() {
            self.picker = None;
        } else if self.busy() {
            self.stop();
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
            KeyCode::Enter | KeyCode::Tab => return self.pick(),
            KeyCode::Char(letter) if !ctrl => picker.write(letter.encode_utf8(&mut [0; 4])),
            _ => return,
        }
        self.suggest();
    }

    /// Keeps the list of projects in step with what is being written.
    pub fn suggest(&mut self) {
        let Some(picker) = &self.picker else { return };
        if picker.kind == Kind::Contexts {
            let written = picker.query.text().trim().parse().ok().filter(|tokens| *tokens >= models::LEAST_CONTEXT);
            let items = self.contexts(written);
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
        if let Some(action) = self.picker.as_ref().and_then(Picker::chosen) {
            self.picker = None;
            self.act(action);
        }
    }

    fn key_in_question(&mut self, key: KeyEvent, typed_before: Instant) {
        let Some(question) = &mut self.question else { return };
        match key.code {
            KeyCode::Up => question.scroll = question.scroll.saturating_sub(1),
            KeyCode::Down => question.scroll += 1,
            KeyCode::PageUp => question.scroll = question.scroll.saturating_sub(10),
            KeyCode::PageDown => question.scroll += 10,
            KeyCode::Tab => self.choose(Choice::Explain),
            KeyCode::Esc => self.stop(),
            KeyCode::Char(letter) => {
                let was_writing = question.since.saturating_duration_since(typed_before) < TYPING;
                if was_writing && question.since.elapsed() < TYPING {
                    return;
                }
                let (letter, texts) = (letter.to_ascii_uppercase(), t());
                if letter == texts.yes_key {
                    self.choose(Choice::Yes);
                } else if letter == texts.always_key {
                    self.choose(Choice::Always);
                } else if letter == texts.no_key {
                    self.choose(Choice::No);
                }
            }
            _ => {}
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
                    Approval::Command { command } | Approval::Verify { command } => {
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

    fn answer(&mut self, decision: Decision) {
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
            KeyCode::Esc if self.busy() => self.stop(),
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
            KeyCode::Char(letter) if !ctrl => self.editor.insert(letter.encode_utf8(&mut [0; 4])),
            KeyCode::BackTab if !explaining => self.act(Action::Plan),
            KeyCode::Backspace if alt || ctrl => self.editor.delete_word(),
            KeyCode::Backspace => self.editor.backspace(),
            KeyCode::Delete => self.editor.delete(),
            KeyCode::Left => self.editor.left(),
            KeyCode::Right => self.editor.right(),
            KeyCode::Home => self.editor.home(),
            KeyCode::End => self.editor.end(),
            KeyCode::PageUp => self.scroll += 10,
            KeyCode::PageDown => self.scroll = self.scroll.saturating_sub(10),
            KeyCode::Up if self.at_home() && self.editor.is_empty() && !self.recent().is_empty() => {
                self.home_choice = self.home_choice.saturating_sub(1);
            }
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
        let text = self.editor.send();
        if self.question.as_ref().is_some_and(Question::explainable) {
            self.answer(Decision::No { reason: Some(text) });
        } else if self.busy() {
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

    fn ask(&mut self, text: String) {
        self.session.get_or_insert_with(|| Session::new(&text));
        self.rules.lock().unwrap().all_edits = false;
        self.add(Block::User(text.clone()));
        self.scroll = 0;
        self.streaming = None;
        let cancel = self.start(t().thinking);
        self.send(Job::Ask { text, cancel });
    }

    pub fn open_commands(&mut self) {
        let items = COMMANDS.iter().zip(t().commands).map(|((action, shortcut), (name, slash))| Item {
            label: name.into(),
            detail: format!("{shortcut:<11}{slash:>12}"),
            action: action.clone(),
        });
        self.picker = Some(Picker::new(Kind::Commands, items.collect()));
    }

    // ---------------------------------------------------------------- commands

    pub fn act(&mut self, action: Action) {
        let needs_rest = matches!(
            action,
            Action::New
                | Action::Sessions
                | Action::Open(_)
                | Action::Undo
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
            Action::Open(id) => self.open(id),
            Action::Plan => {
                self.planning = !self.planning;
                self.send(Job::Plan(self.planning));
                self.tell(if self.planning { t().planning_on } else { t().planning_off });
            }
            Action::Auto => {
                let mut rules = self.rules.lock().unwrap();
                rules.level = rules.level.next();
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
                self.send(Job::Undo);
            }
            Action::Compact => {
                self.start(t().shortening);
                self.send(Job::Compact);
            }
            Action::Test => {
                let cancel = self.start(t().running_tests);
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
            Action::HowToAddExtras => {
                let path = |path: Result<PathBuf, String>| path.map(|path| projects::shown(&path)).unwrap_or_default();
                self.add(Block::Note((t().how_to_add)(&path(config::skills_folder()), &path(config::file()))));
            }
            Action::Models => match self.info.models.clone() {
                Some(models) => self.picker = Some(Picker::new(Kind::Models, model_items(&models))),
                None => self.act(Action::Status),
            },
            Action::UseModel(path) => self.use_model(&path),
            Action::Contexts => match self.info.models.as_ref().and_then(|models| models.fixed_context()) {
                Some(tokens) => self.tell((t().context_is_fixed)(tokens)),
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
                Extra::Server { name, tools: 0 } => (name, "MCP".into()),
                Extra::Server { name, tools } => (name, format!("MCP · {}", (t().tools)(*tools))),
            };
            Item { label: format!("{mark} {name}"), detail, action: Action::Toggle(extra) }
        };
        let add = Item { label: t().add_extra.into(), detail: String::new(), action: Action::HowToAddExtras };
        self.info.extras.list(&self.info.root).into_iter().map(item).chain([add]).collect()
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

    fn leave_conversation(&mut self) {
        self.entries.clear();
        self.session = None;
        self.streaming = None;
        self.context = None;
        self.scroll = 0;
        self.home_choice = 0;
        self.work = Work::Idle;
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
            self.add(Block::User(question.clone()));
            self.add(Block::Answer(answer.clone()));
        }
        self.send(Job::History(session.turns.clone()));
        self.session = Some(session);
    }

    // ---------------------------------------------------------------- news from the agent

    pub fn receive(&mut self, news: News) {
        match news {
            News::Agent(event) => self.event(event),
            News::InLine => self.doing(t().in_line),
            News::Git(state) => {
                self.star_since = Instant::now();
                self.git = Some(state);
            }
            News::Approve { request, score, reply } => {
                if self.cancel.is_cancelled() {
                    return; // dropping `reply` answers no
                }
                let argv = match &request {
                    Approval::Command { command } | Approval::Verify { command } => command_words(command).ok(),
                    _ => None,
                };
                let risky = argv.as_ref().is_some_and(|argv| needs_person(argv, &self.workspace));
                let note = match argv.filter(|_| self.info.sandbox).map(|argv| reach(&argv)) {
                    Some(Reach::Project) => t().inside_project,
                    Some(Reach::Internet) => t().inside_internet,
                    Some(Reach::Computer) => t().outside_sandbox,
                    None if risky => t().risky,
                    None => "",
                };
                self.picker = None;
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
                });
            }
            News::Judging => self.doing(t().judging),
            News::Scored(score) => {
                self.doing(t().running_command);
                if let Some(entry) = self.entries.last_mut()
                    && let Block::Step { target, .. } = &mut entry.block
                {
                    *target += &format!(" · {}", (t().score)(score.into()));
                    entry.lines = None;
                }
            }
            News::Applied { diff: applied } => {
                if let Some(entry) = self.entries.last_mut()
                    && let Block::Step { diff, .. } = &mut entry.block
                {
                    entry.open = applied.lines().count() <= SHORT_DIFF;
                    *diff = Some(applied);
                    entry.lines = None;
                }
            }
            News::Answered { result, history, files, tests_fail } => {
                self.look();
                self.answered(result, history, &files, tests_fail);
            }
            News::Undone(result) => {
                self.look();
                self.work = Work::Idle;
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
            News::Tested(result) => {
                self.work = Work::Idle;
                match result {
                    Some(result) => {
                        let state = if result.ok { StepState::Done } else { StepState::Failed };
                        self.finish_step(state, if result.ok { t().passed } else { t().failed });
                        if !result.ok {
                            self.add(Block::Note(result.output));
                        }
                    }
                    None => self.finish_step(StepState::Denied, t().no_tests),
                }
            }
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
                self.doing(t().thinking);
            }
            Event::Text(text) => {
                self.doing(t().writing);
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
                // The streamed answer is always the latest block, because tools only start after it.
                if let Some(index) = self.streaming.take() {
                    self.entries.truncate(index);
                }
                if !text.trim().is_empty() {
                    self.add(Block::Answer(text));
                }
            }
            Event::ToolStarted { name, target } => {
                self.doing(if name == "run_command" { t().running_command } else { t().working });
                self.step(&name, &target);
            }
            Event::ToolFinished { status, summary, .. } => match status {
                Status::Done => {
                    self.look();
                    self.finish_step(StepState::Done, &describe(&summary));
                }
                Status::Denied => self.finish_step(StepState::Denied, t().not_allowed),
                // The reason is written for the model, which reads it and tries again.
                Status::Failed => self.finish_step(StepState::Failed, t().did_not_work),
            },
            Event::VerifyStarted => {
                self.doing(t().running_tests);
                self.step("verify", "");
            }
            Event::VerifyFinished(result) => {
                let state = if result.ok { StepState::Done } else { StepState::Failed };
                self.finish_step(state, if result.ok { t().passed } else { t().failed });
            }
            Event::VerifySkipped => self.finish_step(StepState::Denied, t().did_not_run),
            Event::ExtraFailed { name, error } => self.add(Block::Note((t().extra_failed)(&name, &error))),
            Event::Compacted { .. } => self.tell(t().context_was_full),
        }
    }

    fn look(&self) {
        let _ = self.info.look.send(());
    }

    fn doing(&mut self, now: &'static str) {
        if let Work::Busy { what, .. } = &mut self.work {
            *what = now;
        }
    }

    fn step(&mut self, name: &str, target: &str) {
        self.add(Block::Step {
            name: name.into(),
            target: target.into(),
            state: StepState::Running,
            summary: String::new(),
            diff: None,
        });
    }

    fn finish_step(&mut self, end: StepState, text: &str) {
        let running = |entry: &&mut Entry| matches!(entry.block, Block::Step { state: StepState::Running, .. });
        if let Some(entry) = self.entries.iter_mut().rev().find(running)
            && let Block::Step { state, summary, .. } = &mut entry.block
        {
            (*state, *summary) = (end, text.into());
            entry.lines = None;
        }
    }

    fn answered(&mut self, result: Result<Answer, Error>, history: Vec<Exchange>, files: &[String], tests_fail: bool) {
        self.question = None;
        self.work = Work::Idle;
        self.finish_step(StepState::Denied, t().interrupted);
        match result {
            Ok(answer) => {
                let note = match answer.stop {
                    Stop::Finished => None,
                    Stop::RoundLimit => Some(t().round_limit),
                    Stop::Repeating => Some(t().repeating),
                    Stop::Refused => Some(t().refused_a_lot),
                    Stop::NothingDone => Some(t().nothing_done),
                    Stop::CutOff => Some(t().cut_off),
                };
                if let Some(note) = note {
                    self.add(Block::Note(note.into()));
                }
                if tests_fail {
                    self.add(Block::Note(t().tests_still_fail.into()));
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
        session.turns.extend(history.last().cloned());
        session.updated = now();
        if let Err(error) = self.store.save(session) {
            self.tell((t().not_saved)(&error.to_string()));
        }
        self.sessions = self.store.list();
    }
}

/// What a tool did, in words.
pub fn step_name(name: &str, state: StepState) -> String {
    let Some((_, [doing, done, not_done])) = t().steps.iter().find(|(tool, _)| *tool == name) else {
        return name.into(); // from outside Kern
    };
    match state {
        StepState::Running => doing,
        StepState::Done => done,
        // "Edited" would be a lie when the edit was refused.
        StepState::Denied | StepState::Failed => not_done,
    }
    .to_string()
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

    use super::*;
    use crate::config::Config;

    fn app() -> (tempfile::TempDir, App, Receiver<Job>) {
        let folder = tempfile::tempdir().unwrap();
        let workspace = Workspace::new(folder.path()).unwrap();
        let info = Info {
            project: "loja".into(),
            root: folder.path().into(),
            look: mpsc::channel().0,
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
        assert_eq!(answer.try_recv(), Ok(Decision::Yes));
        assert_eq!(app.editor.text(), "mai");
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
    fn a_message_sent_while_busy_waits_for_its_turn() {
        let (_folder, mut app, jobs) = app();
        press(&mut app, "um\ndois\n");
        assert!(matches!(jobs.try_recv(), Ok(Job::Ask { text, .. }) if text == "um"));
        assert!(jobs.try_recv().is_err());
        let result = Ok(Answer { text: "oi".into(), stop: Stop::Finished });
        let history = vec![Exchange::new("um", "oi")];
        app.receive(News::Answered { result, history, files: Vec::new(), tests_fail: false });
        assert!(matches!(jobs.try_recv(), Ok(Job::Ask { text, .. }) if text == "dois"));
        assert_eq!(app.store.list()[0].turns.len(), 1);
    }
}

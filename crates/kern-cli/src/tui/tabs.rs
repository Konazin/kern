//! One tab for each project, each with its own agent, conversation and permissions. They share the model.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use kern_core::Agent;
use kern_llm::Backend;
use kern_tools::{Access, Sandbox, Toolbox, Workspace, repository_state};

use super::app::{About, App, Info, Wish, Work};
use super::picker::Kind;
use super::turns::{Place, SharedModel, Turns};
use super::worker::{self, Gate, News, Prepare, Rules};
use crate::extras::Catalog;
use crate::language::t;
use crate::models::{self, Models};
use crate::projects;
use crate::sessions::Store;

/// How often git is read again, for what changes outside Kern.
const LOOK: Duration = Duration::from_secs(5);
/// A star that has just lit up twinkles for a while.
const TWINKLE: Duration = Duration::from_secs(6);

pub type MakeSandbox = Box<dyn Fn() -> Result<Option<Sandbox>, String>>;

/// What every tab uses.
pub struct Shared {
    pub data: PathBuf,
    pub model: Arc<dyn Backend>,
    pub settings: kern_core::Config,
    /// Score from which a command runs without asking.
    pub cut: u16,
    /// Commands of the model have internet without asking.
    pub internet: Arc<AtomicBool>,
    /// Of commands, and of tests and builds, when the person chose them.
    pub timeouts: [Option<Duration>; 2],
    pub task_list: bool,
    /// Makes the place where the commands of one tab run.
    pub sandbox: MakeSandbox,
    pub extras: Arc<Catalog>,
    pub about: About,
    /// `None` when there is nothing to choose, as in the demo.
    pub models: Option<Arc<Models>>,
    /// Gets the model ready. Called before each request.
    pub prepare: Prepare,
}

/// What a tab says from far away.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    Quiet,
    Working,
    /// Needs an answer.
    Waiting,
    /// Finished while the person was in another tab.
    Done,
    Failed,
}

pub struct Mark {
    pub name: String,
    pub signal: Signal,
    /// Time since the star lit up, while it twinkles.
    pub twinkle: Option<Duration>,
}

struct Tab {
    app: App,
    news: Receiver<News>,
    worker: JoinHandle<()>,
    /// It finished and the person has not looked yet.
    unseen: bool,
    signal: Signal,
    lit: Instant,
}

impl Tab {
    fn signal(&self) -> Signal {
        match self.app.work {
            _ if self.app.question.is_some() => Signal::Waiting,
            Work::Busy { .. } => Signal::Working,
            Work::Failed if self.unseen => Signal::Failed,
            _ if self.unseen => Signal::Done,
            _ => Signal::Quiet,
        }
    }
}

pub struct Tabs {
    shared: Shared,
    turns: Arc<Turns>,
    list: Vec<Tab>,
    pub current: usize,
    opened: u64,
    /// The tabs of last time, before this one started.
    before: Vec<(PathBuf, Option<u64>)>,
    /// Closed tabs whose task may still be stopping.
    leaving: Vec<JoinHandle<()>>,
}

impl Tabs {
    pub fn new(shared: Shared, project: &Path) -> Result<Self, String> {
        let before = projects::last_tabs(&shared.data);
        let (list, leaving) = Default::default();
        let mut tabs = Self { shared, turns: Arc::default(), list, current: 0, opened: 0, before, leaving };
        tabs.open(project)?;
        if tabs.before.len() > 1 {
            tabs.app().tell(t().can_reopen);
        }
        Ok(tabs)
    }

    pub fn app(&mut self) -> &mut App {
        &mut self.list[self.current].app
    }

    pub fn apps(&self) -> impl Iterator<Item = &App> {
        self.list.iter().map(|tab| &tab.app)
    }

    pub fn apps_mut(&mut self) -> impl Iterator<Item = &mut App> {
        self.list.iter_mut().map(|tab| &mut tab.app)
    }

    /// Opens a project, or goes to its tab when it is already open.
    fn open(&mut self, project: &Path) -> Result<(), String> {
        let workspace = Workspace::new(project).map_err(|error| format!("{}: {error}", project.display()))?;
        if let Some(index) = self.list.iter().position(|tab| tab.app.root() == workspace.root()) {
            self.go(index);
            return Ok(());
        }
        let shared = &self.shared;
        let rules = Arc::new(Mutex::new(Rules::default()));
        let (sender, news) = mpsc::channel();
        self.opened += 1;
        let place = Place { turns: self.turns.clone(), tab: self.opened, news: sender.clone() };
        let sandbox = (shared.sandbox)()?;
        let held = sandbox.is_some();
        let (model, cut) = (shared.model.clone(), shared.cut);
        let gate = Arc::new(Gate::new(workspace.clone(), rules.clone(), place.clone(), model, held, cut));
        let mut tools = Toolbox::new(workspace.root(), &shared.data, Access::Full, gate.clone())
            .map_err(|error| error.to_string())?;
        tools.set_sandbox(sandbox);
        tools.set_internet(shared.internet.clone());
        let [commands, checks] = shared.timeouts;
        tools.set_timeouts(commands, checks);
        tools.set_task_list(shared.task_list);
        tools.set_extras(shared.extras.open(workspace.root()));
        let model = SharedModel { model: shared.model.clone(), place };
        let agent = Agent::new(Arc::new(model), tools, shared.settings.clone());
        let (jobs, worker) = worker::start(agent, gate, shared.prepare.clone());

        let root = workspace.root().to_path_buf();
        projects::remember(&shared.data, &root);
        let info = Info {
            project: projects::name(&root),
            root,
            about: shared.about.clone(),
            sandbox: held,
            extras: shared.extras.clone(),
            data: shared.data.clone(),
            models: shared.models.clone(),
            look: watch_git(workspace.clone(), sender.clone()),
            news: sender,
            thinking: shared.settings.thinking.clone(),
            limited: shared.settings.limited.clone(),
            persona: shared.settings.about.clone(),
            internet: shared.internet.clone(),
            abilities: {
                let model = shared.model.clone();
                Arc::new(move || model.abilities())
            },
        };
        let store = Store::open(&shared.data, &workspace);
        let app = App::new(info, workspace, store, rules, jobs);
        self.list.push(Tab { app, news, worker, unseen: false, signal: Signal::Quiet, lit: Instant::now() });
        self.go(self.list.len() - 1);
        Ok(())
    }

    fn go(&mut self, index: usize) {
        if index < self.list.len() {
            self.current = index;
            self.list[index].unseen = false;
            self.app().arrive();
        }
    }

    /// Closes the current tab. The last one closes Kern.
    fn close(&mut self) {
        if self.list.len() == 1 {
            self.app().quit = true;
            return;
        }
        let mut tab = self.list.remove(self.current);
        let shells = tab.app.close();
        self.leaving.extend(shells);
        self.leaving.push(tab.worker);
        self.go(self.current.min(self.list.len() - 1));
    }

    /// Keeps which tabs are open. A tab alone is not worth it, since the opening screen has its conversations.
    fn remember(&self) {
        if self.list.len() > 1 {
            let tabs: Vec<_> =
                self.list.iter().map(|tab| (tab.app.root().to_path_buf(), tab.app.conversation())).collect();
            projects::save_tabs(&self.shared.data, &tabs);
        }
    }

    fn reopen(&mut self) {
        if self.before.is_empty() {
            return self.app().tell(t().nothing_to_reopen);
        }
        let first = self.current;
        for (project, conversation) in std::mem::take(&mut self.before) {
            if let Err(error) = self.open(&project) {
                self.app().tell(error);
                continue;
            }
            // What is already being talked about stays.
            if let Some(id) = conversation
                && self.app().at_home()
            {
                self.app().open(id);
            }
        }
        self.go(first);
        self.remember();
    }

    /// Does what a tab asked for and could not do alone.
    pub fn obey(&mut self) {
        let Some(wish) = self.app().wish.take() else { return };
        match wish {
            Wish::Open(path) => match self.open(&path) {
                Ok(()) => self.remember(),
                Err(error) => self.app().tell(error),
            },
            Wish::Reopen => self.reopen(),
            Wish::Close => self.close(),
            Wish::Go(index) => self.go(index),
            Wish::Step(by) => {
                let count = self.list.len() as isize;
                self.go((self.current as isize + by).rem_euclid(count) as usize);
            }
        }
    }

    /// Reads the news of every tab. Returns whether the screen may have changed.
    pub fn receive(&mut self) -> bool {
        let mut changed = false;
        let mut said = None;
        let mut ended = false;
        for (index, tab) in self.list.iter_mut().enumerate() {
            let here = index == self.current;
            let was_busy = tab.app.busy();
            while let Ok(item) = tab.news.try_recv() {
                tab.app.receive(item);
                changed |= here;
            }
            ended |= was_busy && !tab.app.busy();
            tab.unseen |= !here && was_busy && !tab.app.busy();
            let signal = tab.signal();
            if signal == tab.signal {
                continue;
            }
            changed = true;
            tab.signal = signal;
            tab.lit = Instant::now();
            let name = &tab.app.info.project;
            said = match signal {
                _ if here => continue,
                Signal::Waiting => Some((t().tab_waits)(name)),
                Signal::Done => Some((t().tab_done)(name)),
                Signal::Failed => Some((t().tab_failed)(name)),
                Signal::Quiet | Signal::Working => continue,
            };
        }
        if ended {
            self.remember();
        }
        if let Some(text) = said {
            self.app().tell(text);
        }
        if let Some(shared) = self.shared.models.clone() {
            let coming = models::coming(&shared);
            if self.app().coming != coming {
                self.app().coming = coming;
                changed = true;
            }
            let news = shared.endpoints.news();
            if self.app().heard != news {
                self.app().heard = news;
                if self.app().picker.as_ref().is_some_and(|picker| picker.kind == Kind::Endpoints) {
                    self.app().suggest();
                    changed = true;
                }
            }
            if let Some((model, result)) = shared.downloaded() {
                self.app().downloaded(model, result);
                changed = true;
            }
        }
        changed
    }

    pub fn marks(&self) -> Vec<Mark> {
        let repeated = |name: &str| self.list.iter().filter(|tab| tab.app.info.project == name).count() > 1;
        let mark = |(index, tab): (usize, &Tab)| {
            let info = &tab.app.info;
            let parent = info.root.parent().map(projects::name).unwrap_or_default();
            // The current tab already shows everything it has to say.
            let signal = match tab.signal() {
                Signal::Working => Signal::Working,
                _ if index == self.current => Signal::Quiet,
                signal => signal,
            };
            Mark {
                name: if repeated(&info.project) { format!("{parent}/{}", info.project) } else { info.project.clone() },
                signal,
                twinkle: Some(tab.lit.elapsed())
                    .filter(|time| *time < TWINKLE && !matches!(signal, Signal::Quiet | Signal::Working)),
            }
        };
        self.list.iter().enumerate().map(mark).collect()
    }

    /// Stops everything. Each worker may own the model's process, so waiting for them is what stops it.
    pub fn quit(self) {
        let Self { shared, mut list, leaving, .. } = self;
        let shells: Vec<_> = list.iter_mut().flat_map(|tab| tab.app.close()).collect();
        let workers: Vec<_> = list.into_iter().map(|tab| tab.worker).chain(leaving).chain(shells).collect();
        if let Some(models) = &shared.models {
            models.close();
        }
        drop(shared);
        workers.into_iter().for_each(|worker| drop(worker.join()));
    }
}

/// Reads git in a thread of its own, now and then and whenever someone uses the returned sender.
fn watch_git(workspace: Workspace, news: mpsc::Sender<News>) -> mpsc::Sender<()> {
    let (look, looks) = mpsc::channel();
    thread::spawn(move || {
        let mut last = None;
        loop {
            let started = Instant::now();
            if let Ok(state) = repository_state(&workspace)
                && last.as_ref() != Some(&state)
            {
                last = Some(state.clone());
                if news.send(News::Git(state)).is_err() {
                    return;
                }
            }
            // A huge repository is read less often, to leave the processor alone.
            match looks.recv_timeout(LOOK.max(started.elapsed() * 20)) {
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
                _ => while looks.try_recv().is_ok() {},
            }
        }
    });
    look
}

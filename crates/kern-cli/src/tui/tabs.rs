//! One tab for each project, each with its own agent, conversation and permissions. They share the model.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use kern_core::Agent;
use kern_llm::Backend;
use kern_tools::{Access, ExternalTool, Toolbox, Workspace, repository_state};

use super::app::{About, App, Info, Wish, Work};
use super::turns::{Place, SharedModel, Turns};
use super::worker::{self, Gate, News, Prepare, Rules};
use crate::language::t;
use crate::models::{self, Models};
use crate::projects;
use crate::sessions::Store;

/// How often git is read again, for what changes outside Kern.
const LOOK: Duration = Duration::from_secs(5);
/// A star that has just lit up twinkles for a while.
const TWINKLE: Duration = Duration::from_secs(6);

/// What every tab uses.
pub struct Shared {
    pub data: PathBuf,
    pub model: Arc<dyn Backend>,
    pub settings: kern_core::Config,
    /// Score from which a command runs without asking.
    pub cut: u16,
    /// Tools from outside Kern.
    pub external: Vec<Arc<dyn ExternalTool>>,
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
    /// Closed tabs whose task may still be stopping.
    leaving: Vec<JoinHandle<()>>,
}

impl Tabs {
    pub fn new(shared: Shared, project: &Path) -> Result<Self, String> {
        let mut tabs =
            Self { shared, turns: Arc::default(), list: Vec::new(), current: 0, opened: 0, leaving: Vec::new() };
        tabs.open(project)?;
        Ok(tabs)
    }

    pub fn app(&mut self) -> &mut App {
        &mut self.list[self.current].app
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
        let gate =
            Arc::new(Gate::new(workspace.clone(), rules.clone(), place.clone(), shared.model.clone(), shared.cut));
        let mut tools = Toolbox::new(workspace.root(), &shared.data, Access::Full, gate.clone())
            .map_err(|error| error.to_string())?;
        for tool in &shared.external {
            tools.add_external(tool.clone())?;
        }
        let model = SharedModel { model: shared.model.clone(), place };
        let agent = Agent::new(Arc::new(model), tools, shared.settings.clone());
        let (jobs, worker) = worker::start(agent, gate, shared.prepare.clone());

        let root = workspace.root().to_path_buf();
        projects::remember(&shared.data, &root);
        let info = Info {
            project: projects::name(&root),
            root,
            about: shared.about.clone(),
            data: shared.data.clone(),
            models: shared.models.clone(),
            look: watch_git(workspace.clone(), sender),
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
        tab.app.stop();
        self.leaving.push(tab.worker);
        self.go(self.current.min(self.list.len() - 1));
    }

    /// Does what a tab asked for and could not do alone.
    pub fn obey(&mut self) {
        let Some(wish) = self.app().wish.take() else { return };
        match wish {
            Wish::Open(path) => {
                if let Err(error) = self.open(&path) {
                    self.app().tell(error);
                }
            }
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
        for (index, tab) in self.list.iter_mut().enumerate() {
            let here = index == self.current;
            let was_busy = tab.app.busy();
            while let Ok(item) = tab.news.try_recv() {
                tab.app.receive(item);
                changed |= here;
            }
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
        if let Some(text) = said {
            self.app().tell(text);
        }
        if let Some(shared) = self.shared.models.clone() {
            let coming = models::coming(&shared);
            if self.app().coming != coming {
                self.app().coming = coming;
                changed = true;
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
        list.iter_mut().for_each(|tab| tab.app.stop());
        let workers: Vec<_> = list.into_iter().map(|tab| tab.worker).chain(leaving).collect();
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

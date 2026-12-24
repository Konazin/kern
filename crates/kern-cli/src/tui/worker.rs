//! The agent works in its own thread, so the screen never freezes. They talk only through messages.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use super::turns::{Leaving, Place};
use kern_core::{Agent, Answer, Error, Event};
use kern_llm::Cancel;
use kern_tools::{
    Access, Approval, Approver, Decision, RepositoryState, UndoReport, Verification, Workspace, command_words, is_safe,
};

pub type Prepare = Arc<dyn Fn(&Cancel) -> Result<(), kern_llm::Error> + Send + Sync>;

pub enum Job {
    Ask { text: String, cancel: Cancel },
    Undo,
    Test { cancel: Cancel },
    Plan(bool),
    History(Vec<(String, String)>),
    Compact,
}

pub enum News {
    Agent(Event),
    /// Another tab is using the model.
    InLine,
    /// `None` outside a repository.
    Git(Option<RepositoryState>),
    Approve {
        request: Approval,
        reply: Sender<Decision>,
    },
    /// An edit was approved, by the person or by a rule.
    Applied {
        diff: String,
    },
    Answered {
        result: Result<Answer, Error>,
        history: Vec<(String, String)>,
        files: Vec<String>,
        tests_fail: bool,
    },
    Undone(Result<Option<UndoReport>, String>),
    Tested(Option<Verification>),
    Compacted(bool),
}

/// What runs without asking.
#[derive(Default)]
pub struct Rules {
    /// Edits, and commands that only read the project or test it.
    pub auto: bool,
    /// Edits of the current task only.
    pub all_edits: bool,
    pub commands: HashSet<String>,
    /// From outside Kern, with any arguments.
    pub tools: HashSet<String>,
}

/// Asks the person through the screen, unless a rule already answers.
pub struct Gate {
    workspace: Workspace,
    rules: Arc<Mutex<Rules>>,
    place: Place,
    cancel: Mutex<Cancel>,
    /// The person asked for the tests, so asking again would be silly.
    testing: AtomicBool,
}

impl Gate {
    pub fn new(workspace: Workspace, rules: Arc<Mutex<Rules>>, place: Place) -> Self {
        Self { workspace, rules, place, cancel: Mutex::default(), testing: AtomicBool::new(false) }
    }

    fn known(&self, request: &Approval) -> bool {
        let rules = self.rules.lock().unwrap();
        match request {
            Approval::Write { .. } => rules.auto || rules.all_edits,
            Approval::Command { command } | Approval::Verify { command } => {
                let safe = || command_words(command).is_ok_and(|argv| is_safe(&argv, &self.workspace));
                self.testing.load(Ordering::Relaxed) || rules.commands.contains(command) || (rules.auto && safe())
            }
            Approval::External { tool, .. } => rules.tools.contains(tool),
            Approval::Commit { .. } => false,
        }
    }

    fn ask(&self, request: &Approval) -> Decision {
        let (reply, answer) = mpsc::channel();
        // The person may take long, so another tab can use the model meanwhile.
        self.place.leave();
        if self.place.news.send(News::Approve { request: request.clone(), reply }).is_err() {
            return false.into();
        }
        let cancel = self.cancel.lock().unwrap().clone();
        loop {
            match answer.recv_timeout(Duration::from_millis(50)) {
                Ok(decision) => return decision,
                Err(RecvTimeoutError::Timeout) if !cancel.is_cancelled() => {}
                Err(_) => return false.into(),
            }
        }
    }
}

impl Approver for Gate {
    fn approve(&self, request: &Approval) -> Decision {
        let decision = if self.known(request) { Decision::Yes } else { self.ask(request) };
        if decision == Decision::Yes
            && let Approval::Write { diff, .. } = request
        {
            let _ = self.place.news.send(News::Applied { diff: diff.clone() });
        }
        decision
    }
}

/// Runs jobs until the sender goes away. `prepare` gets the model ready before the first request.
pub fn start(mut agent: Agent, gate: Arc<Gate>, prepare: Prepare) -> (Sender<Job>, JoinHandle<()>) {
    let (sender, jobs) = mpsc::channel();
    let handle = thread::spawn(move || work(&mut agent, &gate, &prepare, &jobs));
    (sender, handle)
}

fn work(agent: &mut Agent, gate: &Gate, prepare: &Prepare, jobs: &Receiver<Job>) {
    while let Ok(job) = jobs.recv() {
        let news = match job {
            Job::Ask { text, cancel } => {
                *gate.cancel.lock().unwrap() = cancel.clone();
                let _leaving = Leaving(&gate.place);
                let ready = gate.place.enter(&cancel).and_then(|()| prepare(&cancel));
                let result = ready.map_err(Error::from).and_then(|()| {
                    agent.ask(&text, &cancel, &mut |event| {
                        let _ = gate.place.news.send(News::Agent(event));
                    })
                });
                let report = agent.report();
                News::Answered {
                    result,
                    files: report.files_changed.clone(),
                    tests_fail: report.verification.as_ref().is_some_and(|v| !v.ok),
                    history: agent.history().to_vec(),
                }
            }
            Job::Undo => News::Undone(agent.tools().undo()),
            Job::Test { cancel } => {
                *gate.cancel.lock().unwrap() = cancel.clone();
                gate.testing.store(true, Ordering::Relaxed);
                let result = agent.tools().verify(&cancel);
                gate.testing.store(false, Ordering::Relaxed);
                News::Tested(result)
            }
            Job::Compact => News::Compacted(agent.compact()),
            Job::Plan(on) => {
                agent.tools().set_access(if on { Access::Read } else { Access::Full });
                continue;
            }
            Job::History(history) => {
                agent.set_history(history);
                continue;
            }
        };
        if gate.place.news.send(news).is_err() {
            return;
        }
    }
}

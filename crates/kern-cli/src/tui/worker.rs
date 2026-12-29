//! The agent works in its own thread, so the screen never freezes. They talk only through messages.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use super::turns::{Leaving, Place};
use crate::judge;
use kern_core::{Agent, Answer, Error, Event, Exchange};
use kern_llm::{Backend, Cancel};
use kern_tools::{
    Access, Approval, Approver, Decision, Extras, Limits, Moment, RepositoryState, UndoReport, Verification, Workspace,
    can_be_judged, command_words, is_safe, run_for_person, split_diff,
};

pub type Prepare = Arc<dyn Fn(&Cancel) -> Result<(), kern_llm::Error> + Send + Sync>;

pub enum Job {
    Ask {
        text: String,
        /// Commands that the person ran since the last request, with what they said.
        ran: String,
        /// So that its changes can be undone together with the conversation.
        moment: Moment,
        cancel: Cancel,
    },
    Undo,
    /// Puts back the files from a moment on, and then the conversation from a message on.
    Back {
        since: Moment,
        message: Option<usize>,
    },
    Test {
        cancel: Cancel,
    },
    Plan(bool),
    History(Vec<Exchange>),
    Extras(Extras),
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
        /// Too low to run without asking.
        score: Option<u16>,
        reply: Sender<Decision>,
    },
    /// The model is giving a score to a command.
    Judging,
    /// The command runs because of this score.
    Scored(u16),
    /// An edit was approved, by the person or by a rule.
    Applied {
        diff: String,
    },
    Answered {
        result: Result<Answer, Error>,
        history: Vec<Exchange>,
        files: Vec<String>,
        /// The tests, or the compiler, as they were left.
        failed: Option<Verification>,
    },
    Undone(Result<Option<UndoReport>, String>),
    WentBack {
        result: Result<Option<UndoReport>, String>,
        message: Option<usize>,
    },
    Tested(Option<Verification>),
    /// All that the person's command said so far, and how it ended.
    Ran {
        id: u64,
        output: String,
        end: Option<Ended>,
    },
    Compacted(bool),
}

/// How a command of the person ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ended {
    /// `None` when something stopped it.
    Code(Option<i32>),
    TimedOut,
    /// It did not even start.
    Failed(String),
}

/// How much the agent does by itself. Each level includes the one before.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Level {
    #[default]
    Ask,
    /// Edits, and commands that only read the project or test it.
    Edit,
    /// Also commands with a good score from the model. Only with a sandbox, because the score can be wrong.
    Score,
}

impl Level {
    pub fn next(self, sandbox: bool) -> Self {
        match self {
            Self::Ask => Self::Edit,
            Self::Edit if sandbox => Self::Score,
            Self::Edit | Self::Score => Self::Ask,
        }
    }
}

/// What runs without asking.
#[derive(Default)]
pub struct Rules {
    pub level: Level,
    /// Edits of the current task only.
    pub all_edits: bool,
    pub commands: HashSet<String>,
    /// Commands that get internet when they fail without it.
    pub internet: HashSet<String>,
    /// From outside Kern, with any arguments: who provides it and its name.
    pub tools: HashSet<(String, String)>,
}

/// Asks the person through the screen, unless a rule already answers.
pub struct Gate {
    workspace: Workspace,
    rules: Arc<Mutex<Rules>>,
    place: Place,
    model: Arc<dyn Backend>,
    /// What an approved command runs may only change the project.
    sandbox: bool,
    /// From this score on, a command runs.
    cut: u16,
    /// What the person asked for, which helps to judge a command.
    task: Mutex<String>,
    cancel: Mutex<Cancel>,
    /// The person asked for the tests, so asking again would be silly.
    testing: AtomicBool,
}

impl Gate {
    pub fn new(
        workspace: Workspace,
        rules: Arc<Mutex<Rules>>,
        place: Place,
        model: Arc<dyn Backend>,
        sandbox: bool,
        cut: u16,
    ) -> Self {
        let (task, cancel) = Default::default();
        Self { workspace, rules, place, model, sandbox, cut, task, cancel, testing: AtomicBool::new(false) }
    }

    /// Only commands that the fixed rules leave undecided go to the model. It is asked while the task still has its
    /// turn, and without an answer the person decides.
    fn score(&self, request: &Approval) -> Option<u16> {
        let (Approval::Command { command } | Approval::Verify { command, .. }) = request else { return None };
        let undecided = command_words(command).is_ok_and(|argv| can_be_judged(&argv, &self.workspace));
        if self.rules.lock().unwrap().level != Level::Score || !self.sandbox || !undecided {
            return None;
        }
        let _ = self.place.news.send(News::Judging);
        let (task, cancel) = (self.task.lock().unwrap().clone(), self.cancel.lock().unwrap().clone());
        judge::score(self.model.as_ref(), &self.workspace, &task, command, &cancel)
    }

    fn known(&self, request: &Approval) -> bool {
        let rules = self.rules.lock().unwrap();
        match request {
            Approval::Write { .. } => rules.level != Level::Ask || rules.all_edits,
            // Kern chose this command, and the sandbox holds what the project's own scripts do.
            Approval::Verify { held: true, .. } if rules.level != Level::Ask => true,
            Approval::Command { command } | Approval::Verify { command, .. } => {
                let safe = || command_words(command).is_ok_and(|argv| is_safe(&argv, &self.workspace));
                self.testing.load(Ordering::Relaxed)
                    || rules.commands.contains(command)
                    || (rules.level != Level::Ask && safe())
            }
            Approval::Internet { command } => rules.internet.contains(command),
            Approval::External { source, tool, .. } => rules.tools.contains(&(source.clone(), tool.clone())),
            Approval::Commit { .. } => false,
        }
    }

    fn ask(&self, request: &Approval, score: Option<u16>) -> Decision {
        let (reply, answer) = mpsc::channel();
        // The person may take long, so another tab can use the model meanwhile.
        self.place.leave();
        if self.place.news.send(News::Approve { request: request.clone(), score, reply }).is_err() {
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
        let decision = if self.known(request) {
            Decision::Yes
        } else {
            match self.score(request) {
                Some(score) if score >= self.cut => {
                    let _ = self.place.news.send(News::Scored(score));
                    Decision::Yes
                }
                score => self.ask(request, score),
            }
        };
        if let Approval::Write { diff, .. } = request {
            let diff = match &decision {
                Decision::Yes => diff.clone(),
                Decision::Part { refused } => split_diff(diff, refused).0,
                Decision::No { .. } => return decision,
            };
            let _ = self.place.news.send(News::Applied { diff });
        }
        decision
    }
}

/// The person may be waiting for a whole build.
const PATIENCE: Duration = Duration::from_secs(24 * 60 * 60);
const OUTPUT: usize = 64 * 1024;

/// Runs a command of the person beside the agent, which may be busy.
pub fn run_command(id: u64, command: String, folder: PathBuf, cancel: Cancel, news: Sender<News>) -> JoinHandle<()> {
    thread::spawn(move || {
        let limits = Limits { timeout: PATIENCE, output: OUTPUT };
        let result = run_for_person(&command, &folder, &limits, &cancel, &mut |output| {
            let _ = news.send(News::Ran { id, output, end: None });
        });
        let (output, end) = match result {
            Ok(done) if done.timed_out => (done.text, Ended::TimedOut),
            Ok(done) => (done.text, Ended::Code(done.code)),
            Err(error) => (String::new(), Ended::Failed(error.to_string())),
        };
        let _ = news.send(News::Ran { id, output, end: Some(end) });
    })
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
            Job::Ask { text, ran, moment, cancel } => {
                agent.tools().set_moment(moment);
                *gate.cancel.lock().unwrap() = cancel.clone();
                *gate.task.lock().unwrap() = text.clone();
                let _leaving = Leaving(&gate.place);
                let ready = gate.place.enter(&cancel).and_then(|()| prepare(&cancel));
                let result = ready.map_err(Error::from).and_then(|()| {
                    agent.ask(&format!("{text}{ran}"), &cancel, &mut |event| {
                        let _ = gate.place.news.send(News::Agent(event));
                    })
                });
                let report = agent.report();
                News::Answered {
                    result,
                    files: report.files_changed.clone(),
                    failed: report.verification.clone().filter(|check| !check.ok),
                    history: agent.history().to_vec(),
                }
            }
            Job::Undo => News::Undone(agent.tools().undo()),
            Job::Back { since, message } => News::WentBack { result: agent.tools().undo_since(since), message },
            Job::Test { cancel } => {
                *gate.cancel.lock().unwrap() = cancel.clone();
                gate.testing.store(true, Ordering::Relaxed);
                agent.tools().forget_tests();
                let tools = agent.tools();
                let result = tools.verify(&tools.checks(None), &cancel);
                gate.testing.store(false, Ordering::Relaxed);
                News::Tested(result)
            }
            Job::Compact => News::Compacted(agent.compact()),
            Job::Plan(on) => {
                agent.tools().set_access(if on { Access::Read } else { Access::Full });
                continue;
            }
            Job::Extras(extras) => {
                agent.tools().set_extras(extras);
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

#[cfg(test)]
mod tests {
    use kern_llm::{Message, Piece, Request, Turn};
    use serde_json::Value;

    use super::*;

    /// Always has the same opinion.
    struct Opinion(Option<f64>);

    impl Backend for Opinion {
        fn chat(&self, _: &Request, _: &Cancel, _: &mut dyn FnMut(Piece)) -> Result<Turn, kern_llm::Error> {
            Err(kern_llm::Error::Cancelled)
        }

        fn yes_or_no(&self, _: &[Message], _: &Cancel) -> Option<f64> {
            self.0
        }

        fn count_prompt(&self, _: &[Message], _: &[Value]) -> Option<usize> {
            None
        }

        fn context_window(&self) -> Option<usize> {
            None
        }

        fn model_name(&self) -> Option<String> {
            None
        }
    }

    /// Whether the person was asked, and the score that they saw. They always say no.
    fn asked(level: Level, opinion: Option<f64>, command: &str) -> Option<Option<u16>> {
        asked_in(true, level, opinion, command)
    }

    fn asked_in(sandbox: bool, level: Level, opinion: Option<f64>, command: &str) -> Option<Option<u16>> {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("long.py"), "x = 1\n".repeat(1000)).unwrap();
        let (news, received) = mpsc::channel();
        let rules = Arc::new(Mutex::new(Rules { level, ..Rules::default() }));
        let place = Place { turns: Arc::default(), tab: 1, news };
        let workspace = Workspace::new(folder.path()).unwrap();
        let gate = Gate::new(workspace, rules, place, Arc::new(Opinion(opinion)), sandbox, 850);
        let request = Approval::Command { command: command.into() };
        let person = thread::spawn(move || {
            received.iter().find_map(|news| match news {
                News::Approve { score, .. } => Some(score),
                _ => None,
            })
        });
        let decision = gate.approve(&request);
        drop(gate);
        let asked = person.join().unwrap();
        assert_eq!(decision == Decision::Yes, asked.is_none());
        asked
    }

    #[test]
    fn a_good_score_runs_only_what_the_rules_leave_undecided() {
        assert_eq!(asked(Level::Score, Some(0.9), "python main.py"), None);
        assert_eq!(asked(Level::Score, Some(0.84), "python main.py"), Some(Some(840)));
        assert_eq!(asked(Level::Score, None, "python main.py"), Some(None));
        assert_eq!(asked(Level::Edit, Some(1.0), "python main.py"), Some(None));
        for never in ["rm main.py", "git push", "curl x", "git checkout -- ."] {
            assert_eq!(asked(Level::Score, Some(1.0), never), Some(None), "{never}");
        }
        assert_eq!(asked(Level::Score, Some(1.0), "python long.py"), Some(None), "the model would see only its start");
        assert_eq!(asked_in(false, Level::Score, Some(1.0), "python main.py"), Some(None), "nothing holds it");
    }
}

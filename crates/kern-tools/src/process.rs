//! Runs a program without a shell, with a time limit and bounded output.

use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use kern_llm::Cancel;

use crate::sandbox::Sandbox;

const POLL: Duration = Duration::from_millis(15);
/// How often the output of a running command is told.
const TELL: Duration = Duration::from_millis(200);

/// Variables a build or test normally needs. Everything else, API keys included, stays out.
const ENVIRONMENT: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LANG",
    "LC_ALL",
    "TERM",
    "TMPDIR",
    "VIRTUAL_ENV",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "GOPATH",
    "JAVA_HOME",
    "SYSTEMROOT",
    "SYSTEMDRIVE",
    "WINDIR",
    "COMSPEC",
    "PATHEXT",
    "TEMP",
    "TMP",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "PROGRAMDATA",
    "PROGRAMFILES",
    "PROGRAMFILES(X86)",
    "NUMBER_OF_PROCESSORS",
];

pub struct Limits {
    pub timeout: Duration,
    pub output: usize,
}

#[derive(Debug)]
pub struct Output {
    /// `None` when the process was stopped by a signal or by us.
    pub code: Option<i32>,
    pub text: String,
    pub timed_out: bool,
}

impl Output {
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }
}

pub fn environment() -> HashMap<String, OsString> {
    std::env::vars_os()
        .filter_map(|(key, value)| Some((key.into_string().ok()?, value)))
        .filter(|(key, _)| ENVIRONMENT.contains(&key.to_uppercase().as_str()))
        .collect()
}

/// Finds the program the way a terminal in `cwd` would. Many Linux systems only ship `python3`,
/// while small models nearly always write `python`.
pub fn find_program(name: &str, cwd: &Path) -> Option<PathBuf> {
    let path = std::env::var_os("PATH");
    let find = |name: &str| which::which_in(name, path.as_ref(), cwd).ok();
    find(name).or_else(|| if name == "python" { find("python3") } else { None })
}

/// Where a command runs: free, or inside the sandbox with or without internet.
pub enum Place<'a> {
    Free,
    Inside {
        sandbox: &'a Sandbox,
        /// Read here too, besides those of the sandbox.
        folders: &'a [PathBuf],
        internet: bool,
    },
}

pub fn run(
    argv: &[String],
    cwd: &Path,
    place: &Place,
    extra_env: &[(&str, &str)],
    limits: &Limits,
    cancel: &Cancel,
) -> io::Result<Output> {
    let (name, args) = argv.split_first().ok_or_else(|| io::Error::other("empty command"))?;
    let program = find_program(name, cwd)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("program not found: {name}")))?;
    let mut environment = environment();
    let mut command = match place {
        Place::Free => {
            let mut command = Command::new(program);
            command.args(args);
            command
        }
        Place::Inside { sandbox, folders, internet } => {
            environment.insert("TMPDIR".into(), "/tmp".into());
            sandbox.wrap(&program, args, cwd, folders, *internet)
        }
    };
    command.current_dir(cwd).env_clear().envs(environment).envs(extra_env.iter().copied());
    follow(command, limits, cancel, &mut |_| {})
}

/// Runs what the person typed, in their own shell and with everything they have: it is their computer and their
/// command. `on_text` receives all of the output so far, a few times per second.
pub fn run_for_person(
    command: &str,
    cwd: &Path,
    limits: &Limits,
    cancel: &Cancel,
    on_text: &mut dyn FnMut(String),
) -> io::Result<Output> {
    #[cfg(unix)]
    let mut shell = {
        let program = std::env::var_os("SHELL").filter(|shell| !shell.is_empty()).unwrap_or_else(|| "/bin/sh".into());
        let mut shell = Command::new(program);
        shell.arg("-c").arg(command);
        shell
    };
    #[cfg(windows)]
    let mut shell = {
        let mut shell = Command::new("cmd");
        // As it is: `cmd` does not understand the quotes that Rust would add.
        std::os::windows::process::CommandExt::raw_arg(&mut shell, format!("/C {command}"));
        shell
    };
    shell.current_dir(cwd);
    follow(shell, limits, cancel, on_text)
}

/// Starts a command and gathers its output until it ends, is stopped or takes too long.
fn follow(
    mut command: Command,
    limits: &Limits,
    cancel: &Cancel,
    on_text: &mut dyn FnMut(String),
) -> io::Result<Output> {
    let (reader, writer) = io::pipe()?;
    command.stdin(Stdio::null()).stdout(writer.try_clone()?).stderr(writer);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = command.spawn()?;
    drop(command); // it still holds the write side of the pipe

    let capture = Arc::new(Mutex::new(Capture::new(limits.output)));
    let (finished, done) = mpsc::channel::<()>();
    let sink = Arc::clone(&capture);
    thread::spawn(move || {
        drain(reader, &sink);
        drop(finished);
    });

    let started = Instant::now();
    let mut timed_out = false;
    let (mut told, mut size) = (Instant::now(), 0);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        timed_out = started.elapsed() > limits.timeout;
        if timed_out || cancel.is_cancelled() {
            stop_tree(&mut child);
            break child.wait()?;
        }
        if told.elapsed() >= TELL {
            told = Instant::now();
            let capture = capture.lock().unwrap();
            if capture.received != size {
                size = capture.received;
                on_text(capture.text());
            }
        }
        thread::sleep(POLL);
    };
    // A background process may keep the pipe open, so do not wait for it forever.
    let _ = done.recv_timeout(Duration::from_secs(1));
    let text = capture.lock().unwrap().text();
    Ok(Output { code: if timed_out { None } else { status.code() }, text, timed_out })
}

fn drain(mut reader: impl Read, sink: &Mutex<Capture>) {
    let mut buffer = [0; 8192];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => return,
            Ok(size) => sink.lock().unwrap().push(&buffer[..size]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

#[cfg(unix)]
pub fn stop_tree(child: &mut Child) {
    // SAFETY: the child was started as the leader of its own group, so this only reaches its descendants.
    unsafe { libc::killpg(child.id() as libc::pid_t, libc::SIGKILL) };
}

#[cfg(windows)]
pub fn stop_tree(child: &mut Child) {
    let _ = Command::new("taskkill")
        .args(["/T", "/F", "/PID", &child.id().to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = child.kill();
}

/// Keeps the start of the output and, with more room, its end, where test failures are.
struct Capture {
    head: Vec<u8>,
    tail: VecDeque<u8>,
    head_limit: usize,
    tail_limit: usize,
    dropped: usize,
    received: usize,
}

impl Capture {
    fn new(limit: usize) -> Self {
        let head_limit = limit / 4;
        Self {
            head: Vec::new(),
            tail: VecDeque::new(),
            head_limit,
            tail_limit: limit - head_limit,
            dropped: 0,
            received: 0,
        }
    }

    fn push(&mut self, bytes: &[u8]) {
        self.received += bytes.len();
        let room = (self.head_limit - self.head.len()).min(bytes.len());
        self.head.extend_from_slice(&bytes[..room]);
        self.tail.extend(&bytes[room..]);
        let excess = self.tail.len().saturating_sub(self.tail_limit);
        self.tail.drain(..excess);
        self.dropped += excess;
    }

    fn text(&self) -> String {
        let (head, tail) = (self.head.clone(), self.tail.iter().copied());
        if self.dropped == 0 {
            // Joined before decoding, so a letter split between the two halves survives.
            return clean(&head.into_iter().chain(tail).collect::<Vec<_>>());
        }
        let tail: Vec<u8> = tail.collect();
        format!("{}\n[... {} bytes omitted ...]\n{}", clean(&head), self.dropped, clean(&tail))
    }
}

/// Cuts the middle of a text that came from somewhere else.
pub fn shorten(text: &str, limit: usize) -> String {
    let mut capture = Capture::new(limit);
    capture.push(text.as_bytes());
    capture.text()
}

fn clean(bytes: &[u8]) -> String {
    static COLORS: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"\x1b\[[0-9;?]*[A-Za-z]").unwrap());
    COLORS.replace_all(&String::from_utf8_lossy(bytes), "").replace("\r\n", "\n").trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_output_keeps_both_ends() {
        let mut capture = Capture::new(40);
        capture.push(b"start-----");
        capture.push(&[b'x'; 500]);
        capture.push(b"the failure is here");
        let text = capture.text();
        assert!(text.starts_with("start-----") && text.ends_with("the failure is here"));
        assert!(text.contains("bytes omitted"));
    }

    #[cfg(unix)]
    mod unix {
        use super::*;

        fn sh(script: &str, timeout: Duration, cancel: &Cancel) -> Output {
            let argv = ["sh", "-c", script].map(String::from);
            run(&argv, Path::new("/tmp"), &Place::Free, &[], &Limits { timeout, output: 4000 }, cancel).unwrap()
        }

        #[test]
        fn output_code_and_errors_are_captured() {
            let output = sh("echo um; echo dois >&2; exit 3", Duration::from_secs(5), &Cancel::default());
            assert_eq!((output.code, output.text.as_str()), (Some(3), "um\ndois"));
        }

        #[test]
        fn the_persons_command_has_a_real_shell_and_shows_its_output_as_it_comes() {
            let limits = Limits { timeout: Duration::from_secs(5), output: 4000 };
            let mut seen = Vec::new();
            let command = "echo um | tr u U; sleep 0.6; echo dois; exit 4";
            let output =
                run_for_person(command, Path::new("/tmp"), &limits, &Cancel::default(), &mut |text| seen.push(text));
            let output = output.unwrap();
            assert_eq!((output.code, output.text.as_str()), (Some(4), "Um\ndois"));
            assert_eq!(seen, ["Um"]);
        }

        #[test]
        fn the_time_limit_stops_the_whole_tree() {
            let marker = tempfile::tempdir().unwrap();
            let file = marker.path().join("late");
            let started = Instant::now();
            let script = format!("(sleep 2; touch {}) & sleep 30", file.display());
            assert!(sh(&script, Duration::from_millis(300), &Cancel::default()).timed_out);
            assert!(started.elapsed() < Duration::from_secs(2));
            thread::sleep(Duration::from_millis(2300));
            assert!(!file.exists(), "a grandchild survived the time limit");
        }

        #[test]
        fn a_background_process_does_not_hold_the_agent() {
            let started = Instant::now();
            sh("sleep 20 & echo pronto", Duration::from_secs(10), &Cancel::default());
            assert!(started.elapsed() < Duration::from_secs(3));
        }

        #[test]
        fn secrets_are_not_passed_on() {
            assert!(environment().contains_key("PATH"));
            assert!(environment().keys().all(|key| ENVIRONMENT.contains(&key.to_uppercase().as_str())));
        }
    }
}

//! Gets a model from the internet with `curl`, which Windows, macOS and nearly every Linux already have. Kern itself
//! only talks to the model on this machine, so it does not carry the code of a secure connection.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

/// Left free on the disk, because a full one stops much more than Kern.
const SPARE: u64 = 1_000_000_000;
/// Attempts in a row that bring nothing before giving up.
const ATTEMPTS: u32 = 4;
const PAUSE: Duration = Duration::from_secs(2);

/// One exact file. The hash means that nobody can swap it, neither on the way nor at the source.
#[derive(Clone, Debug)]
pub struct Source {
    pub url: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// The person stopped it. What came is kept.
    Stopped,
    NoCurl,
    /// Needed and free, in bytes.
    NoRoom(u64, u64),
    /// Another Kern is getting the same file.
    Taken,
    /// The file is not the expected one, and was deleted.
    Wrong,
    /// In the words of `curl`.
    Network(String),
    Disk(String),
}

impl From<io::Error> for Problem {
    fn from(error: io::Error) -> Self {
        Self::Disk(error.to_string())
    }
}

#[derive(Default)]
struct Shared {
    /// On the disk, counting what came before.
    done: AtomicU64,
    /// When data began to arrive, and how much there was.
    began: OnceLock<(Instant, u64)>,
    stopped: AtomicBool,
    curl: Mutex<Option<Child>>,
}

pub struct Download {
    pub file: PathBuf,
    bytes: u64,
    shared: Arc<Shared>,
    worker: JoinHandle<Result<(), Problem>>,
}

/// Where the file stays until it is complete.
fn partial(file: &Path) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(".part");
    name.into()
}

/// Whether there is room for this many more bytes.
fn room(folder: &Path, bytes: u64) -> io::Result<Result<(), Problem>> {
    let free = fs4::available_space(folder)?;
    Ok(if bytes > 0 && free < bytes + SPARE { Err(Problem::NoRoom(bytes + SPARE, free)) } else { Ok(()) })
}

/// Whether the rest of this file fits where it would go. The folder may not exist yet.
pub fn fits(file: &Path, bytes: u64) -> bool {
    let folder = file.ancestors().skip(1).find(|folder| folder.is_dir());
    folder.is_some_and(|folder| matches!(room(folder, bytes.saturating_sub(already(file))), Ok(Ok(()))))
}

/// How much of this file came in another time.
pub fn already(file: &Path) -> u64 {
    fs::metadata(partial(file)).map_or(0, |data| data.len())
}

impl Download {
    pub fn start(source: Source, file: PathBuf) -> Self {
        let shared = Arc::new(Shared::default());
        shared.done.store(already(&file), Ordering::Relaxed);
        let (bytes, theirs, target) = (source.bytes, shared.clone(), file.clone());
        let worker = thread::spawn(move || theirs.get(&source, &target));
        Self { file, bytes, shared, worker }
    }

    pub fn progress(&self) -> Progress {
        let done = self.shared.done.load(Ordering::Relaxed);
        let left = self.shared.began.get().and_then(|(since, before)| {
            let (time, came) = (since.elapsed(), done.saturating_sub(*before));
            // The first moments say nothing about the rest.
            (time > Duration::from_secs(3) && came > 0)
                .then(|| time.mul_f64(self.bytes.saturating_sub(done) as f64 / came as f64))
        });
        Progress { done, bytes: self.bytes, left }
    }

    pub fn finished(&self) -> bool {
        self.worker.is_finished()
    }

    /// Waits for the end.
    pub fn end(self) -> Result<PathBuf, Problem> {
        let result = self.worker.join().unwrap_or_else(|_| Err(Problem::Disk("panic".into())));
        result.map(|()| self.file)
    }

    pub fn stop(&self) {
        self.shared.stopped.store(true, Ordering::SeqCst);
        // It may be waiting for a connection that does not answer.
        if let Some(curl) = self.shared.curl.lock().unwrap().as_mut() {
            let _ = curl.kill();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Progress {
    pub done: u64,
    pub bytes: u64,
    /// Unknown until there is something to measure.
    pub left: Option<Duration>,
}

impl Progress {
    pub fn percent(&self) -> u64 {
        self.done * 100 / self.bytes.max(1)
    }
}

impl Shared {
    fn stopped(&self) -> Result<(), Problem> {
        if self.stopped.load(Ordering::SeqCst) { Err(Problem::Stopped) } else { Ok(()) }
    }

    fn get(&self, source: &Source, file: &Path) -> Result<(), Problem> {
        let folder = file.parent().unwrap_or(Path::new("."));
        fs::create_dir_all(folder)?;
        let part = partial(file);
        let mut disk = OpenOptions::new().read(true).append(true).create(true).open(&part)?;
        match disk.try_lock() {
            Err(TryLockError::WouldBlock) => return Err(Problem::Taken),
            // Some network disks have no locks, and that is not a reason to refuse them.
            Err(TryLockError::Error(_)) | Ok(()) => {}
        }
        room(folder, source.bytes.saturating_sub(disk.metadata()?.len()))??;

        let mut hash = Sha256::new();
        self.done.store(0, Ordering::Relaxed);
        self.copy(&mut disk, &mut hash, None)?;
        let mut failures = 0;
        while self.done.load(Ordering::Relaxed) < source.bytes {
            let before = self.done.load(Ordering::Relaxed);
            let Err(problem) = self.fetch(source, &mut disk, &mut hash) else { continue };
            failures = if self.done.load(Ordering::Relaxed) > before { 1 } else { failures + 1 };
            if !matches!(problem, Problem::Network(_)) || failures == ATTEMPTS {
                return Err(problem);
            }
            thread::sleep(PAUSE);
            self.stopped()?;
        }
        let found: String = hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
        let right = self.done.load(Ordering::Relaxed) == source.bytes && found == source.sha256;
        if right {
            disk.sync_all()?;
        }
        // Windows renames and deletes only what is closed.
        drop(disk);
        if !right {
            fs::remove_file(&part)?;
            return Err(Problem::Wrong);
        }
        Ok(fs::rename(&part, file)?)
    }

    /// Brings what is missing, as far as the connection goes.
    fn fetch(&self, source: &Source, disk: &mut File, hash: &mut Sha256) -> Result<(), Problem> {
        let done = self.done.load(Ordering::Relaxed);
        let mut command = Command::new("curl");
        command
            .args(["--fail", "--location", "--silent", "--show-error", "--connect-timeout", "20"])
            // A connection that crawls is as good as dead.
            .args(["--speed-limit", "1024", "--speed-time", "30"])
            .args(["--continue-at", &done.to_string(), "--url", &source.url])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut curl = command.spawn().map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => Problem::NoCurl,
            _ => error.into(),
        })?;
        let (output, errors) = (curl.stdout.take(), curl.stderr.take());
        *self.curl.lock().unwrap() = Some(curl);
        let copied = self.stopped().and_then(|()| match output {
            Some(mut output) => self.copy(&mut output, hash, Some(disk)),
            None => Ok(()),
        });
        // Without `kill`, a failure of ours would leave it waiting for someone to read.
        let mut curl = self.curl.lock().unwrap().take();
        if let (Err(_), Some(curl)) = (&copied, curl.as_mut()) {
            let _ = curl.kill();
        }
        let status = curl.map(|mut curl| curl.wait()).transpose()?;
        copied?;
        self.stopped()?;
        if status.is_some_and(|status| status.success()) && self.done.load(Ordering::Relaxed) > done {
            return Ok(());
        }
        let mut text = String::new();
        if let Some(mut errors) = errors {
            let _ = errors.read_to_string(&mut text);
        }
        Err(Problem::Network(text.lines().last().unwrap_or("curl").trim_start_matches("curl: ").trim().into()))
    }

    /// Reads to the end, counting and hashing. What comes from the internet also goes to the disk.
    fn copy(&self, from: &mut impl Read, hash: &mut Sha256, mut disk: Option<&mut File>) -> Result<(), Problem> {
        let mut buffer = vec![0; 256 * 1024];
        loop {
            self.stopped()?;
            let size = match from.read(&mut buffer) {
                Ok(0) => return Ok(()),
                Ok(size) => size,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error.into()),
            };
            if let Some(disk) = &mut disk {
                disk.write_all(&buffer[..size])?;
                self.began.get_or_init(|| (Instant::now(), self.done.load(Ordering::Relaxed)));
            }
            hash.update(&buffer[..size]);
            self.done.fetch_add(size as u64, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    use super::*;

    fn content() -> Vec<u8> {
        (0..900_000u32).map(|n| (n * 7 % 251) as u8).collect()
    }

    /// Serves `content`, dropping the connection after `most` bytes each time.
    fn server(most: usize) -> Source {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/model.gguf", listener.local_addr().unwrap());
        thread::spawn(move || {
            for stream in listener.incoming() {
                let (mut stream, content) = (stream.unwrap(), content());
                let mut start = 0;
                for line in BufReader::new(stream.try_clone().unwrap()).lines() {
                    let line = line.unwrap_or_default().to_lowercase();
                    if let Some(range) = line.strip_prefix("range: bytes=") {
                        start = range.trim_end_matches('-').parse().unwrap();
                    }
                    if line.is_empty() {
                        break;
                    }
                }
                let (size, last) = (content.len(), content.len() - 1);
                let head = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{last}/{size}\r\nConnection: close\r\n\r\n",
                    size - start
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&content[start..size.min(start + most)]);
            }
        });
        let sha256 = Sha256::digest(content()).iter().map(|byte| format!("{byte:02x}")).collect();
        Source { url, bytes: content().len() as u64, sha256 }
    }

    #[test]
    fn a_dropped_connection_goes_on_from_where_it_was() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("new/model.gguf");
        assert_eq!(Download::start(server(500_000), file.clone()).end(), Ok(file.clone()));
        assert_eq!(fs::read(&file).unwrap(), content());
        assert_eq!(already(&file), 0);
    }

    #[test]
    fn what_came_another_day_is_used() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("model.gguf");
        fs::write(partial(&file), &content()[..400_000]).unwrap();
        assert_eq!(already(&file), 400_000);
        assert_eq!(Download::start(server(usize::MAX / 2), file.clone()).end(), Ok(file.clone()));
        assert_eq!(fs::read(&file).unwrap(), content());
    }

    #[test]
    fn another_file_is_refused_and_deleted() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("model.gguf");
        fs::write(partial(&file), "something else").unwrap();
        assert_eq!(Download::start(server(usize::MAX / 2), file.clone()).end(), Err(Problem::Wrong));
        assert!(!file.exists() && already(&file) == 0);
    }

    #[test]
    fn stopping_does_not_wait_for_a_silent_server_and_keeps_what_came() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("model.gguf");
        fs::write(partial(&file), "abc").unwrap();
        let download = Download::start(Source { url, bytes: 10, sha256: String::new() }, file.clone());
        let _open = listener.accept().unwrap();
        let since = Instant::now();
        download.stop();
        assert_eq!(download.end(), Err(Problem::Stopped));
        assert!(since.elapsed() < Duration::from_secs(5));
        assert_eq!(already(&file), 3);
    }

    #[test]
    fn a_file_larger_than_the_disk_is_refused_before_starting() {
        let folder = tempfile::tempdir().unwrap();
        let source = Source { url: String::new(), bytes: 1 << 60, sha256: String::new() };
        let result = Download::start(source, folder.path().join("model.gguf")).end();
        assert!(matches!(result, Err(Problem::NoRoom(..))));
    }
}

//! Starts `llama-server` for one model and stops it when Kern is done.

use std::fs::File;
use std::io;
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::{Cancel, Error, HttpBackend};

const LOAD_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Clone, Debug)]
pub struct ServerOptions {
    /// Name on PATH or full path of `llama-server`.
    pub binary: PathBuf,
    pub model: PathBuf,
    pub context: usize,
    /// Extra arguments, such as `--device Vulkan0 -ngl 99`.
    pub args: Vec<String>,
    /// Receives the server's own output, so a failed load can be explained.
    pub log: PathBuf,
}

/// A running server. Dropping it stops the process.
pub struct LocalServer {
    child: Child,
    url: String,
}

impl LocalServer {
    pub fn start(options: &ServerOptions, cancel: &Cancel) -> Result<Self, Error> {
        let failed = |what: &str, error: io::Error| Error::Unreachable(format!("{what}: {error}"));
        if !options.model.is_file() {
            return Err(Error::Unreachable(format!("model not found: {}", options.model.display())));
        }
        let port = free_port().map_err(|e| failed("no free port", e))?;
        let log = File::create(&options.log).map_err(|e| failed("cannot write the server log", e))?;
        let errors = log.try_clone().map_err(|e| failed("cannot write the server log", e))?;
        let child = Command::new(&options.binary)
            .arg("--model")
            .arg(&options.model)
            .args(["--host", "127.0.0.1", "--port", &port.to_string()])
            .args(["-c", &options.context.to_string(), "-np", "1", "--jinja"])
            .args(&options.args)
            .stdin(Stdio::null())
            .stdout(log)
            .stderr(errors)
            .spawn()
            .map_err(|e| failed(&format!("cannot start {}", options.binary.display()), e))?;
        let mut server = Self { child, url: format!("http://127.0.0.1:{port}") };
        let backend = HttpBackend::new(&server.url);
        let started = Instant::now();
        while !backend.healthy() {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            if let Ok(Some(status)) = server.child.try_wait() {
                return Err(Error::Unreachable(format!(
                    "llama-server stopped while loading ({status}); see {}",
                    options.log.display()
                )));
            }
            if started.elapsed() > LOAD_TIMEOUT {
                return Err(Error::Unreachable("the model took more than 5 minutes to load".into()));
            }
            thread::sleep(Duration::from_millis(200));
        }
        Ok(server)
    }

    pub fn url(&self) -> &str {
        &self.url
    }
}

impl Drop for LocalServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn free_port() -> io::Result<u16> {
    Ok(TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port())
}

//! Starts `llama-server` for one model and stops it when Kern is done.

use std::fs::{self, File};
use std::io;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::{Cancel, Error, HttpBackend};

const LOAD_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Clone, Debug, PartialEq)]
pub struct ServerOptions {
    /// Name on PATH or full path of `llama-server`.
    pub binary: PathBuf,
    pub model: PathBuf,
    pub context: usize,
    /// Extra arguments, such as `--device Vulkan0 -ngl 99`.
    pub args: Vec<String>,
    /// Keeps the context at 8 bits.
    pub compact: bool,
    /// Leaves less of the card free, for a model that does not fit there whole.
    pub fill: bool,
    /// Megabytes of system memory for conversations that left the slot. llama.cpp would take up to 8 GB.
    pub saved: u64,
    /// Receives the server's own output, so a failed load can be explained.
    pub log: PathBuf,
}

/// Without Resizable BAR the processor sees only 256 MB of a card's memory. llama.cpp's Vulkan backend prefers that
/// small window and then leaves part of the model in system memory: 30 tokens per second instead of 81 on an RX 5700.
/// Other backends ignore the variable. With the whole memory in sight there is nothing to avoid, and newer versions
/// write straight into it.
const KEEP_MODEL_ON_CARD: &str = "GGML_VK_DISABLE_HOST_VISIBLE_VIDMEM";

/// A second slot for short questions on the side. It shares the context with the conversation, so it costs almost no
/// memory, and waiting there must not erase the conversation. As variables, because older servers refuse unknown
/// arguments.
const SHARED_SLOTS: [(&str, &str); 2] = [("LLAMA_ARG_KV_UNIFIED", "1"), ("LLAMA_ARG_CACHE_IDLE_SLOTS", "0")];

/// Models such as Qwen3.5 cannot forget the last tokens, so llama.cpp keeps copies of earlier states to go back to: by
/// default 32 for each slot, 50 MB each with a 4B, and a computer with 8 GB starts to swap. A few copies spread over the
/// conversation are enough to edit the last messages and to open a new one without reading the instructions again.
const FEW_COPIES: [(&str, &str); 2] =
    [("LLAMA_ARG_CTX_CHECKPOINTS", "8"), ("LLAMA_ARG_CHECKPOINT_MIN_SPACING_NT", "256")];

/// Megabytes of the card left free, instead of 1024. GPT OSS 20B on an RX 5700 reads 4 times faster this way: 536 tokens
/// per second against 145, and Unsloth shows the same difference. Why so much is not known. As a variable, because older
/// servers refuse unknown arguments.
const CLOSE_FIT: (&str, &str) = ("LLAMA_ARG_FIT_TARGET", "512");

const EIGHT_BITS: [(&str, &str); 2] = [("LLAMA_ARG_CACHE_TYPE_K", "q8_0"), ("LLAMA_ARG_CACHE_TYPE_V", "q8_0")];

/// Whether some card shows less than half of its memory. Only the Linux driver for AMD cards tells; elsewhere, better
/// safe.
fn small_window(cards: &Path) -> bool {
    let read = |file: PathBuf| fs::read_to_string(file).ok()?.trim().parse::<u64>().ok();
    let windows: Vec<bool> = fs::read_dir(cards)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|card| {
            let device = card.path().join("device");
            Some(read(device.join("mem_info_vis_vram_total"))? < read(device.join("mem_info_vram_total"))? / 2)
        })
        .collect();
    windows.is_empty() || windows.contains(&true)
}

fn command(options: &ServerOptions, port: u16) -> Command {
    let mut command = Command::new(&options.binary);
    command
        .envs(small_window(Path::new("/sys/class/drm")).then_some((KEEP_MODEL_ON_CARD, "1")))
        .envs(SHARED_SLOTS)
        .envs(FEW_COPIES)
        .env("LLAMA_ARG_CACHE_RAM", options.saved.to_string())
        .envs(options.fill.then_some(CLOSE_FIT))
        .envs(options.compact.then_some(EIGHT_BITS).into_iter().flatten())
        .arg("--model")
        .arg(&options.model)
        .args(["--host", "127.0.0.1", "--port", &port.to_string()])
        .args(["-c", &options.context.to_string(), "-np", "2", "--jinja"])
        .args(&options.args);
    command
}

/// A running server. Dropping it stops the process.
pub struct LocalServer {
    child: Child,
    url: String,
}

impl LocalServer {
    pub fn start(options: &ServerOptions, cancel: &Cancel) -> Result<Self, Error> {
        match Self::open(options, cancel) {
            // Another program may have taken the card's last memory in the meantime.
            Err(Error::NotOpened { .. }) if options.fill => {
                Self::start(&ServerOptions { fill: false, ..options.clone() }, cancel)
            }
            // Not every model and card can keep the context at 8 bits. Without `-ngl`, llama.cpp puts on the card
            // only what fits.
            Err(Error::NotOpened { .. }) if options.compact => {
                let mut plain = ServerOptions { compact: false, ..options.clone() };
                if let Some(place) = plain.args.iter().position(|arg| arg == "-ngl") {
                    plain.args.drain(place..(place + 2).min(plain.args.len()));
                }
                Self::open(&plain, cancel)
            }
            result => result,
        }
    }

    fn open(options: &ServerOptions, cancel: &Cancel) -> Result<Self, Error> {
        let failed = |what: &str, error: io::Error| Error::Unreachable(format!("{what}: {error}"));
        if !options.model.is_file() {
            return Err(Error::Unreachable(format!("model not found: {}", options.model.display())));
        }
        let port = free_port().map_err(|e| failed("no free port", e))?;
        let log = File::create(&options.log).map_err(|e| failed("cannot write the server log", e))?;
        let errors = log.try_clone().map_err(|e| failed("cannot write the server log", e))?;
        let child = command(options, port)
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
            if let Ok(Some(_)) = server.child.try_wait() {
                let reason = fs::read(&options.log).ok().and_then(|log| why(&String::from_utf8_lossy(&log)));
                return Err(Error::NotOpened { reason, log: options.log.clone() });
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

/// The reason in the server's log. It repeats the same error at each level, and the first one says the most.
fn why(log: &str) -> Option<String> {
    const MARKS: [&str; 3] = ["error loading model: ", "unable to allocate ", "error: "];
    MARKS.iter().find_map(|mark| {
        let (start, _) = log.match_indices(mark).next()?;
        let from = if mark.starts_with("unable") { start } else { start + mark.len() };
        let line = log[from..].lines().next()?.trim();
        (!line.is_empty()).then(|| line.chars().take(200).collect())
    })
}

fn free_port() -> io::Result<u16> {
    Ok(TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_card_with_a_small_window_needs_the_model_kept_on_it() {
        let cards = tempfile::tempdir().unwrap();
        assert!(small_window(cards.path()), "unknown");
        let device = cards.path().join("card0/device");
        fs::create_dir_all(&device).unwrap();
        fs::write(device.join("mem_info_vram_total"), "8573157376\n").unwrap();
        for (visible, small) in [("268435456\n", true), ("8573157376\n", false)] {
            fs::write(device.join("mem_info_vis_vram_total"), visible).unwrap();
            assert_eq!(small_window(cards.path()), small);
        }
    }

    #[test]
    fn the_persons_arguments_come_last() {
        let options = ServerOptions {
            binary: "llama-server".into(),
            model: "model.gguf".into(),
            context: 8192,
            args: vec!["-ngl".into(), "99".into()],
            compact: false,
            fill: false,
            saved: 0,
            log: "server.log".into(),
        };
        let command = command(&options, 8099);
        assert_eq!(command.get_args().last(), Some("99".as_ref()));
    }

    #[test]
    fn the_log_says_why_a_model_does_not_open() {
        let log = "0.00 I srv load_model: loading model 'x.gguf'\n\
                   0.21 E llama_model_load: error loading model: unknown model architecture: 'new'\n\
                   0.21 E llama_model_load_from_file_impl: failed to load model\n";
        assert_eq!(why(log).unwrap(), "unknown model architecture: 'new'");
        assert_eq!(why("ggml: unable to allocate Vulkan0 buffer\n").unwrap(), "unable to allocate Vulkan0 buffer");
        assert_eq!(why("nothing useful"), None);
    }

    #[test]
    fn the_server_never_grows_without_a_limit() {
        let options = ServerOptions {
            binary: "llama-server".into(),
            model: "model.gguf".into(),
            context: 8192,
            args: Vec::new(),
            compact: false,
            fill: false,
            saved: 0,
            log: "server.log".into(),
        };
        let command = command(&options, 8099);
        for (limit, value) in [("LLAMA_ARG_CACHE_RAM", "0"), ("LLAMA_ARG_CTX_CHECKPOINTS", "8")] {
            assert!(command.get_envs().any(|env| env == (limit.as_ref(), Some(value.as_ref()))), "{limit}");
        }
        let margin = |options: &ServerOptions| {
            super::command(options, 8099).get_envs().any(|(name, _)| name == "LLAMA_ARG_FIT_TARGET")
        };
        assert!(!margin(&options) && margin(&ServerOptions { fill: true, ..options }));
    }
}

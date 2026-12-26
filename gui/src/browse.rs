//! Opens a page in the browser of the system.

use std::process::{Command, Stdio};
use std::thread;

pub fn browse(address: &str) {
    let mut command = if cfg!(windows) {
        let mut command = Command::new("rundll32");
        command.arg("url.dll,FileProtocolHandler");
        command
    } else {
        Command::new(if cfg!(target_os = "macos") { "open" } else { "xdg-open" })
    };
    command.arg(address).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // Waited for, or it would stay in the list of processes.
    thread::spawn(move || command.status());
}

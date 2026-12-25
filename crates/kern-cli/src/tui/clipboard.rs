//! Puts text where Ctrl+V finds it.

use std::env;
use std::io::{Write, stdout};

use arboard::Clipboard;

/// Terminals ignore longer texts.
const LONGEST: usize = 100_000;

/// On Linux the text lives in the program that copied it, so this stays open while Kern is.
#[derive(Default)]
pub struct Copier(Option<Clipboard>);

impl Copier {
    /// Returns whether it worked, as far as Kern can know.
    pub fn copy(&mut self, text: &str) -> bool {
        // Through SSH the clipboard that matters is on the other side, and only the terminal reaches it.
        let far = env::var_os("SSH_CONNECTION").is_some();
        if !far {
            if self.0.is_none() {
                self.0 = Clipboard::new().ok();
            }
            if self.0.as_mut().is_some_and(|clipboard| clipboard.set_text(text).is_ok()) {
                return true;
            }
            self.0 = None; // tried again next time, with a new connection
        }
        let sent = text.len() <= LONGEST && write!(stdout(), "\x1b]52;c;{}\x07", base64(text.as_bytes())).is_ok();
        let _ = stdout().flush();
        sent && far
    }
}

fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for part in bytes.chunks(3) {
        let bits = part.iter().chain([&0, &0]).take(3).fold(0, |bits, byte| bits << 8 | u32::from(*byte));
        for place in 0..4 {
            let letter = LETTERS[(bits >> (18 - 6 * place) & 63) as usize];
            text.push(if place <= part.len() { letter.into() } else { '=' });
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_follows_the_standard() {
        for (text, coded) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("ação", "YcOnw6Nv")] {
            assert_eq!(base64(text.as_bytes()), coded);
        }
    }
}

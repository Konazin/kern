//! A terminal of the person, in the folder of the project. Nothing of it exists before it is opened, and what runs in
//! it has nothing to do with the sandbox or with the model.

use std::borrow::Cow;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::{Config, Term, TermMode, viewport_to_point};
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Rgb};

use crate::palette::Theme;

/// Lines above the screen that can still be seen.
const HISTORY: usize = 5000;
const INK: u32 = 0xf0e6ea;

/// Letters that look the same, from one column on.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub at: usize,
    pub length: usize,
    pub text: String,
    pub ink: u32,
    pub back: Option<u32>,
    pub bold: bool,
    pub italic: bool,
    pub underlined: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mouse {
    Press,
    Move,
    Release,
    Twice,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Size {
    columns: usize,
    rows: usize,
}

impl Size {
    fn window(self) -> WindowSize {
        WindowSize { num_lines: self.rows as u16, num_cols: self.columns as u16, cell_width: 8, cell_height: 17 }
    }
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.columns
    }
}

/// What the thread that reads the programs leaves for the window.
#[derive(Default)]
struct Mailbox {
    door: OnceLock<EventLoopSender>,
    /// The window was already told that there is something new.
    told: AtomicBool,
    over: AtomicBool,
    copied: Mutex<Option<String>>,
    size: Mutex<Option<WindowSize>>,
}

impl Mailbox {
    fn send(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        if let Some(door) = self.door.get() {
            let _ = door.send(Msg::Input(bytes.into()));
        }
    }
}

#[derive(Clone)]
struct Ear {
    mailbox: Arc<Mailbox>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl EventListener for Ear {
    fn send_event(&self, event: Event) {
        match event {
            Event::PtyWrite(text) => return self.mailbox.send(text.into_bytes()),
            Event::TextAreaSizeRequest(answer) => {
                if let Some(size) = *self.mailbox.size.lock().unwrap() {
                    self.mailbox.send(answer(size).into_bytes());
                }
                return;
            }
            // Programs ask for the ground to choose between their light and dark colors.
            Event::ColorRequest(index, answer) => {
                let color = if index == NamedColor::Background as usize { 0x120a0e } else { INK };
                return self.mailbox.send(answer(rgb(color)).into_bytes());
            }
            Event::ClipboardStore(_, text) => *self.mailbox.copied.lock().unwrap() = Some(text),
            Event::Exit | Event::ChildExit(_) => self.mailbox.over.store(true, Ordering::Relaxed),
            Event::Wakeup => {}
            _ => return,
        }
        if !self.mailbox.told.swap(true, Ordering::AcqRel) {
            (self.wake)();
        }
    }
}

pub struct Console {
    term: Arc<FairMutex<Term<Ear>>>,
    mailbox: Arc<Mailbox>,
    size: Size,
    /// Whether it is on the screen. Hidden, its programs go on.
    pub open: bool,
}

impl Console {
    /// `wake` is called from another thread when there is something new to show, once until [`Console::rows`].
    pub fn start(folder: &Path, columns: usize, rows: usize, wake: Arc<dyn Fn() + Send + Sync>) -> io::Result<Self> {
        let size = Size { columns, rows };
        let env = [("TERM", "xterm-256color"), ("COLORTERM", "truecolor"), ("TERM_PROGRAM", "kern")];
        let options = tty::Options {
            working_directory: Some(folder.into()),
            env: env.map(|(name, value)| (name.into(), value.into())).into(),
            ..tty::Options::default()
        };
        let pty = tty::new(&options, size.window(), 0)?;
        let mailbox = Arc::new(Mailbox { size: Mutex::new(Some(size.window())), ..Mailbox::default() });
        let ear = Ear { mailbox: mailbox.clone(), wake };
        let config = Config { scrolling_history: HISTORY, ..Config::default() };
        let term = Arc::new(FairMutex::new(Term::new(config, &size, ear.clone())));
        let reader = EventLoop::new(term.clone(), ear, pty, false, false)?;
        let _ = mailbox.door.set(reader.channel());
        reader.spawn();
        Ok(Self { term, mailbox, size, open: true })
    }

    /// The shell ended.
    pub fn over(&self) -> bool {
        self.mailbox.over.load(Ordering::Relaxed)
    }

    /// What a program put in the clipboard.
    pub fn copied(&self) -> Option<String> {
        self.mailbox.copied.lock().unwrap().take()
    }

    pub fn resize(&mut self, columns: usize, rows: usize) {
        let size = Size { columns, rows };
        if size == self.size {
            return;
        }
        self.size = size;
        self.term.lock().resize(size);
        *self.mailbox.size.lock().unwrap() = Some(size.window());
        if let Some(door) = self.mailbox.door.get() {
            let _ = door.send(Msg::Resize(size.window()));
        }
    }

    pub fn key(&self, key: &str, control: bool, alt: bool, shift: bool) {
        let mode = *self.term.lock().mode();
        if let Some(bytes) = key_bytes(key, control, alt, shift, mode.contains(TermMode::APP_CURSOR)) {
            self.write(bytes);
        }
    }

    pub fn paste(&self, text: &str) {
        // The end of a paste inside the text would let the rest of it run by itself.
        let text = text.replace("\r\n", "\r").replace('\n', "\r").replace('\x1b', "");
        let whole = self.term.lock().mode().contains(TermMode::BRACKETED_PASTE);
        self.write(if whole { format!("\x1b[200~{text}\x1b[201~") } else { text }.into_bytes());
    }

    /// What the person sends goes to where the shell is waiting, at the end.
    fn write(&self, bytes: Vec<u8>) {
        let mut term = self.term.lock();
        term.selection = None;
        term.scroll_display(Scroll::Bottom);
        drop(term);
        self.mailbox.send(bytes);
    }

    pub fn mouse(&self, mouse: Mouse, column: usize, row: usize, right: bool, shift: bool) {
        let mut term = self.term.lock();
        let mode = *term.mode();
        // With Shift the text can be selected even in a program that uses the mouse.
        if mode.intersects(TermMode::MOUSE_MODE) && !shift {
            let moves = mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION);
            let button = if mouse == Mouse::Move { 32 } else { 0 };
            if mouse != Mouse::Twice && (mouse != Mouse::Move || moves) {
                self.report(mode, button, column, row, mouse != Mouse::Release);
            }
            return;
        }
        let point = viewport_to_point(term.grid().display_offset(), Point::new(row, Column(column)));
        let side = if right { Side::Right } else { Side::Left };
        match mouse {
            Mouse::Press => term.selection = Some(Selection::new(SelectionType::Simple, point, side)),
            Mouse::Twice => term.selection = Some(Selection::new(SelectionType::Semantic, point, side)),
            Mouse::Move => {
                if let Some(selection) = &mut term.selection {
                    selection.update(point, side);
                }
            }
            Mouse::Release => {
                if term.selection.as_ref().is_some_and(Selection::is_empty) {
                    term.selection = None;
                }
            }
        }
    }

    fn report(&self, mode: TermMode, button: u8, column: usize, row: usize, pressed: bool) {
        if mode.contains(TermMode::SGR_MOUSE) {
            let end = if pressed { 'M' } else { 'm' };
            self.mailbox.send(format!("\x1b[<{button};{};{}{end}", column + 1, row + 1).into_bytes());
        }
    }

    /// Goes up with a positive number of lines.
    pub fn scroll(&self, lines: i32, column: usize, row: usize) {
        let mut term = self.term.lock();
        let mode = *term.mode();
        if mode.intersects(TermMode::MOUSE_MODE) {
            for _ in 0..lines.abs() {
                self.report(mode, if lines > 0 { 64 } else { 65 }, column, row, true);
            }
        } else if mode.contains(TermMode::ALT_SCREEN) {
            let arrow = if lines > 0 { "\x1bOA" } else { "\x1bOB" };
            self.mailbox.send(arrow.repeat(lines.unsigned_abs() as usize).into_bytes());
        } else {
            term.scroll_display(Scroll::Delta(lines));
        }
    }

    pub fn selected(&self) -> Option<String> {
        self.term.lock().selection_to_string().filter(|text| !text.trim().is_empty())
    }

    /// The last page of this computer that some program wrote on the screen.
    pub fn address(&self) -> Option<String> {
        let term = self.term.lock();
        let (top, end) = (Point::new(Line(0), Column(0)), Point::new(term.bottommost_line(), term.last_column()));
        local_address(&term.bounds_to_string(top, end))
    }

    /// What is on the screen, one line at a time.
    pub fn rows(&self, theme: &Theme, focused: bool) -> Vec<Vec<Run>> {
        self.mailbox.told.store(false, Ordering::Release);
        let term = self.term.lock();
        let content = term.renderable_content();
        let paint = Paint { theme, colors: content.colors };
        let hidden = content.cursor.shape == CursorShape::Hidden;
        let cursor = (!hidden).then_some(content.cursor.point);
        let mut rows = vec![Vec::new(); term.screen_lines()];
        for cell in content.display_iter {
            let row = (cell.point.line.0 + content.display_offset as i32) as usize;
            if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let Some(runs) = rows.get_mut(row) else { continue };
            let selected = content.selection.is_some_and(|range| range.contains(cell.point));
            let mut run = paint.cell(cell.cell, cell.point.column.0, selected);
            if cursor == Some(cell.point) {
                if focused {
                    (run.back, run.ink) = (Some(theme.accent), theme.shift(0x1a0410));
                } else {
                    run.back = Some(theme.shift(0x593343));
                }
            }
            join(runs, run);
        }
        rows.iter_mut().for_each(trim);
        rows
    }
}

impl Drop for Console {
    /// Closes the shell, which closes what it opened.
    fn drop(&mut self) {
        if let Some(door) = self.mailbox.door.get() {
            let _ = door.send(Msg::Shutdown);
        }
    }
}

/// Adds a cell to the end of a line, inside the last run if it looks the same.
fn join(runs: &mut Vec<Run>, new: Run) {
    // Letters from another font are not as wide as a column, so each goes in its place.
    let steady = |run: &Run| run.text.chars().all(|c| matches!(c, ' '..='\u{24f}' | '\u{2500}'..='\u{259f}'));
    if let Some(last) = runs.last_mut()
        && (last.ink, last.back, last.bold, last.italic, last.underlined)
            == (new.ink, new.back, new.bold, new.italic, new.underlined)
        && steady(&new)
        && last.text.chars().next_back().is_some_and(|c| c <= '\u{24f}' || ('\u{2500}'..='\u{259f}').contains(&c))
    {
        last.text += &new.text;
        last.length += new.length;
        return;
    }
    runs.push(new);
}

/// Takes away the blanks at the end, which are most of a screen.
fn trim(runs: &mut Vec<Run>) {
    while let Some(last) = runs.last_mut() {
        if last.back.is_none() && !last.underlined {
            last.text.truncate(last.text.trim_end_matches(' ').len());
            last.length = last.length.min(last.text.chars().count().max(1));
        }
        if !last.text.is_empty() || last.back.is_some() {
            return;
        }
        runs.pop();
    }
}

struct Paint<'a> {
    theme: &'a Theme,
    /// Colors that a program changed.
    colors: &'a Colors,
}

impl Paint<'_> {
    fn cell(&self, cell: &Cell, at: usize, selected: bool) -> Run {
        let flags = cell.flags;
        let mut ink = self.color(cell.fg, flags.contains(Flags::BOLD)).unwrap_or_else(|| self.theme.shift(INK));
        let mut back = self.color(cell.bg, false);
        if flags.contains(Flags::INVERSE) {
            (ink, back) = (back.unwrap_or_else(|| self.theme.shift(0x120a0e)), Some(ink));
        }
        if flags.contains(Flags::DIM) {
            ink = (ink >> 1 & 0x7f_7f7f) + (ink >> 3 & 0x1f_1f1f);
        }
        if selected {
            (ink, back) = (self.theme.shift(0x1a0410), Some(self.theme.soft));
        }
        let letter = if flags.contains(Flags::HIDDEN) || cell.c.is_control() { ' ' } else { cell.c };
        let mut text = String::from(letter);
        text.extend(cell.zerowidth().into_iter().flatten());
        Run {
            at,
            length: if flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 },
            text,
            ink,
            back,
            bold: flags.contains(Flags::BOLD),
            italic: flags.contains(Flags::ITALIC),
            underlined: flags.intersects(Flags::ALL_UNDERLINES),
        }
    }

    /// `None` is the ground of the terminal, or its usual ink.
    fn color(&self, color: Color, bold: bool) -> Option<u32> {
        let index = match color {
            Color::Spec(rgb) => return Some(number(rgb)),
            Color::Indexed(index) => index.into(),
            Color::Named(name) => name as usize,
        };
        if let Some(changed) = self.colors[index] {
            return Some(number(changed));
        }
        let theme = self.theme;
        // The dim ones come after the special ones, and are made dim by their own mark.
        let index = match index {
            0..=255 => index,
            index if index >= NamedColor::DimBlack as usize && index <= NamedColor::DimWhite as usize => {
                index - NamedColor::DimBlack as usize
            }
            _ => return None,
        };
        let named = [
            theme.shift(0x3b2230),
            0xff7a7a,
            0x7be0a4,
            0xffd9a0,
            0x6bb8ff,
            theme.accent,
            0x7fdbe0,
            theme.shift(0xd9c8d0),
            theme.shift(0x8d7680),
            0xff9f9f,
            0xa5f0c2,
            0xffe8c4,
            0x9fd0ff,
            theme.soft,
            0xb0eef2,
            0xffffff,
        ];
        Some(match index {
            0..=7 if bold => named[index + 8],
            0..=15 => named[index],
            16..=231 => {
                let part = |step: usize| if step == 0 { 0 } else { 55 + 40 * step as u32 };
                let index = index - 16;
                part(index / 36) << 16 | part(index / 6 % 6) << 8 | part(index % 6)
            }
            _ => (8 + 10 * (index as u32 - 232)) * 0x01_0101,
        })
    }
}

fn number(color: Rgb) -> u32 {
    u32::from_be_bytes([0, color.r, color.g, color.b])
}

fn rgb(color: u32) -> Rgb {
    let [_, r, g, b] = color.to_be_bytes();
    Rgb { r, g, b }
}

/// What a terminal sends for a key. `None` for the keys that do nothing alone, such as Shift.
fn key_bytes(key: &str, control: bool, alt: bool, shift: bool, application: bool) -> Option<Vec<u8>> {
    use slint::platform::Key;
    let first = key.chars().next()?;
    let is = |key: Key| char::from(key) == first;
    let held = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(control);
    let arrows = [(Key::UpArrow, 'A'), (Key::DownArrow, 'B'), (Key::RightArrow, 'C'), (Key::LeftArrow, 'D')];
    let ends = [(Key::Home, 'H'), (Key::End, 'F'), (Key::F1, 'P'), (Key::F2, 'Q'), (Key::F3, 'R'), (Key::F4, 'S')];
    if let Some((key, letter)) = arrows.into_iter().chain(ends).find(|(key, _)| is(*key)) {
        let function = matches!(key, Key::F1 | Key::F2 | Key::F3 | Key::F4);
        return Some(String::into_bytes(match held {
            1 if application || function => format!("\x1bO{letter}"),
            1 => format!("\x1b[{letter}"),
            _ => format!("\x1b[1;{held}{letter}"),
        }));
    }
    let numbered = [
        (Key::Insert, 2),
        (Key::Delete, 3),
        (Key::PageUp, 5),
        (Key::PageDown, 6),
        (Key::F5, 15),
        (Key::F6, 17),
        (Key::F7, 18),
        (Key::F8, 19),
        (Key::F9, 20),
        (Key::F10, 21),
        (Key::F11, 23),
        (Key::F12, 24),
    ];
    if let Some((_, number)) = numbered.into_iter().find(|(key, _)| is(*key)) {
        let held = if held == 1 { String::new() } else { format!(";{held}") };
        return Some(format!("\x1b[{number}{held}~").into_bytes());
    }
    let mut bytes = if is(Key::Return) {
        vec![b'\r']
    } else if is(Key::Backspace) {
        vec![if control { 0x08 } else { 0x7f }]
    } else if is(Key::Backtab) || is(Key::Tab) && shift {
        return Some(b"\x1b[Z".into());
    } else if is(Key::Tab) || is(Key::Escape) {
        vec![first as u8]
    } else if first.is_control() || ('\u{f700}'..='\u{f8ff}').contains(&first) {
        return None;
    } else if control {
        match first.to_ascii_lowercase() {
            letter @ 'a'..='z' => vec![letter as u8 & 0x1f],
            ' ' | '2' | '@' => vec![0],
            sign @ '['..='_' => vec![sign as u8 & 0x1f],
            '/' => vec![0x1f],
            _ => key.into(),
        }
    } else {
        key.into()
    };
    if alt {
        bytes.insert(0, 0x1b);
    }
    Some(bytes)
}

/// The last address of this computer in a text, such as the one of a server under development.
fn local_address(text: &str) -> Option<String> {
    const HOSTS: [&str; 4] = ["localhost", "127.0.0.1", "0.0.0.0", "[::1]"];
    let found = text.rmatch_indices("http").find_map(|(at, _)| {
        let rest = &text[at..];
        let scheme = ["http://", "https://"].into_iter().find(|scheme| rest.starts_with(scheme))?;
        let whole = |c: char| c.is_ascii_alphanumeric() || ":/.-_[]?=&%~".contains(c);
        let end = rest.find(|c| !whole(c)).unwrap_or(rest.len());
        let place = &rest[scheme.len()..end];
        let host = HOSTS.into_iter().find(|host| place.starts_with(host))?;
        let after = &place[host.len()..];
        (after.is_empty() || after.starts_with([':', '/'])).then(|| rest[..end].trim_end_matches(['.', ':']))
    })?;
    // It means every address of this computer, but browsers do not go there.
    Some(found.replacen("//0.0.0.0", "//127.0.0.1", 1))
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use slint::platform::Key;

    use super::*;
    use crate::palette::THEMES;

    #[test]
    fn keys_become_what_a_terminal_sends() {
        let send = |key: &str, control, alt, shift| key_bytes(key, control, alt, shift, false).unwrap();
        let name = |key: Key| char::from(key).to_string();
        assert_eq!(send("ã", false, false, false), "ã".as_bytes());
        assert_eq!(send("c", true, false, false), [3]);
        assert_eq!(send("b", false, true, false), b"\x1bb");
        assert_eq!(send(&name(Key::UpArrow), false, false, false), b"\x1b[A");
        assert_eq!(send(&name(Key::LeftArrow), true, false, false), b"\x1b[1;5D");
        assert_eq!(key_bytes(&name(Key::UpArrow), false, false, false, true).unwrap(), b"\x1bOA");
        assert_eq!(send(&name(Key::Return), false, false, false), b"\r");
        assert_eq!(send(&name(Key::Backspace), false, false, false), [0x7f]);
        assert_eq!(send(&name(Key::Delete), false, false, false), b"\x1b[3~");
        for alone in [Key::Shift, Key::Control, Key::Alt, Key::Meta, Key::CapsLock] {
            assert_eq!(key_bytes(&name(alone), false, false, false, false), None);
        }
    }

    #[test]
    fn only_pages_of_this_computer_are_offered() {
        let find = |text: &str| local_address(text);
        assert_eq!(find("  ➜  Local:   http://localhost:5173/\n").as_deref(), Some("http://localhost:5173/"));
        assert_eq!(find("on http://0.0.0.0:8000.").as_deref(), Some("http://127.0.0.1:8000"));
        assert_eq!(find("http://127.0.0.1:1 then http://127.0.0.1:2 ok").as_deref(), Some("http://127.0.0.1:2"));
        for other in ["http://example.com", "http://localhost.example.com", "https://localhostx", "nothing"] {
            assert_eq!(find(other), None, "{other}");
        }
    }

    #[test]
    fn letters_that_look_the_same_stay_together() {
        let run = |at, text: &str, ink| Run {
            at,
            length: 1,
            text: text.into(),
            ink,
            back: None,
            bold: false,
            italic: false,
            underlined: false,
        };
        let mut runs = Vec::new();
        for (at, (letter, ink)) in [("a", 1), ("b", 1), ("c", 2), ("➜", 2), ("d", 2), (" ", 2)].into_iter().enumerate()
        {
            join(&mut runs, run(at, letter, ink));
        }
        trim(&mut runs);
        let seen: Vec<_> = runs.iter().map(|run| (run.at, run.length, run.text.as_str())).collect();
        assert_eq!(seen, [(0, 2, "ab"), (2, 1, "c"), (3, 1, "➜"), (4, 1, "d")]);
    }

    #[cfg(unix)]
    #[test]
    fn a_shell_runs_in_the_folder_and_ends() {
        let folder = std::env::temp_dir().canonicalize().unwrap();
        let console = Console::start(&folder, 80, 10, Arc::new(|| {})).unwrap();
        let until = |done: &dyn Fn() -> bool| {
            let began = Instant::now();
            while !done() && began.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(done());
        };
        // Pasted text waits for Enter in shells that know how to tell it apart.
        let run = |line: &str| {
            console.paste(line);
            console.key("\n", false, false, false);
        };
        run("echo $((40 + 2)):$PWD:$TERM");
        let line = format!("42:{}:xterm-256color", folder.display());
        let shown = || {
            let rows = console.rows(&THEMES[0], true);
            rows.iter().any(|runs| runs.iter().map(|run| run.text.as_str()).collect::<String>().contains(&line))
        };
        until(&shown);
        run("exit");
        until(&|| console.over());
    }
}

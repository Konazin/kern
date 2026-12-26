//! Turns the conversation into what the window draws.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::mem;
use std::sync::atomic::{AtomicU32, Ordering};

use kern_cli::language::t;
use kern_cli::tui::app::{Block, Entry, SHORT_OUTPUT, StepState, step_name};
use kern_cli::tui::clock_time;
use slint::{Color, StyledText};

use crate::{DiffLine, Piece, PieceKind};

/// The two colors that follow the theme: what still runs, and code inside a sentence.
static FAINT: AtomicU32 = AtomicU32::new(0x8d7680);
static CODE: AtomicU32 = AtomicU32::new(0xffd9a0);
const GREEN: Color = Color::from_rgb_u8(0x7b, 0xe0, 0xa4);
const RED: Color = Color::from_rgb_u8(0xff, 0x9a, 0x7a);
const YELLOW: Color = Color::from_rgb_u8(0xff, 0xd9, 0xa0);

/// The pieces made from now on have these colors.
pub fn paint(faint: u32, code: u32) {
    FAINT.store(faint, Ordering::Relaxed);
    CODE.store(code, Ordering::Relaxed);
}

fn faint() -> Color {
    Color::from_argb_encoded(0xff00_0000 | FAINT.load(Ordering::Relaxed))
}

/// A part of an answer.
#[derive(Debug, PartialEq, Eq)]
pub enum Part {
    Text(String),
    Code(String),
}

/// Separates the blocks of code, and leaves in the text only the Markdown that the window understands.
pub fn parts(answer: &str) -> Vec<Part> {
    let mut parts = Vec::new();
    let (mut text, mut code): (String, Option<String>) = (String::new(), None);
    let finish = |text: &mut String, parts: &mut Vec<Part>| {
        let written = std::mem::take(text);
        if !written.trim().is_empty() {
            parts.push(Part::Text(written.trim_end().into()));
        }
    };
    for line in answer.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            match code.take() {
                Some(code) => parts.push(Part::Code(code)),
                None => {
                    finish(&mut text, &mut parts);
                    code = Some(String::new());
                }
            }
        } else if let Some(code) = &mut code {
            if !code.is_empty() {
                code.push('\n');
            }
            code.push_str(line);
        } else if trimmed.starts_with('#') {
            let title = trimmed.trim_start_matches('#').trim().replace("**", "");
            leave_air(&mut text);
            text.push_str(&format!("**{title}**\n\n"));
        } else if trimmed.is_empty() {
            leave_air(&mut text);
        } else {
            text.push_str(line);
            text.push('\n');
        }
    }
    // The model may still be writing it.
    parts.extend(code.map(Part::Code));
    finish(&mut text, &mut parts);
    parts
}

/// The paragraphs stay together, so that the mouse can select them all. This empty one keeps them apart.
const AIR: &str = "\n\u{a0}\n\n";

fn leave_air(text: &mut String) {
    if !text.is_empty() && !text.ends_with("\n\n") {
        text.push_str(AIR);
    }
}

fn rich(text: &str) -> StyledText {
    let text = tinted(text);
    StyledText::from_markdown(&text).unwrap_or_else(|_| {
        // Only what is not understood is shown as it was written.
        let paragraph = |part: &str| match StyledText::from_markdown(part) {
            Ok(_) => part.to_string(),
            Err(_) => plain(part),
        };
        let parts: Vec<String> = text.split("\n\n").map(paragraph).collect();
        StyledText::from_markdown(&parts.join("\n\n")).unwrap_or_else(|_| StyledText::from_plain_text(&text))
    })
}

/// Text in which nothing means anything to Markdown.
fn plain(text: &str) -> String {
    text.chars().flat_map(|c| c.is_ascii_punctuation().then_some('\\').into_iter().chain([c])).collect()
}

/// Code inside a sentence gets a color. As code, it would vanish where the system has no monospaced font.
fn tinted(text: &str) -> String {
    let mut lines = Vec::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split('`').collect();
        if parts.len().is_multiple_of(2) {
            lines.push(line.into());
            continue;
        }
        let mut tinted = String::new();
        for (index, part) in parts.into_iter().enumerate() {
            if index % 2 == 0 {
                tinted += part;
            } else {
                tinted += &format!("<font color=\"#{:06x}\">{}</font>", CODE.load(Ordering::Relaxed), plain(part));
            }
        }
        lines.push(tinted);
    }
    lines.join("\n")
}

fn piece(kind: PieceKind, text: &str) -> Piece {
    Piece { kind, text: text.into(), rich: StyledText::from_plain_text(text), color: faint(), ..Piece::default() }
}

/// Lines of a file or of a thought that are seen while the model writes them.
const LIVE_LINES: usize = 12;
const THOUGHT_LETTERS: usize = 280;

fn color(state: StepState) -> Color {
    match state {
        StepState::Drafting | StepState::Running => faint(),
        StepState::Done => GREEN,
        StepState::Denied => YELLOW,
        StepState::Failed => RED,
    }
}

/// The end of a text, in whole lines.
fn tail(text: &str, most: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(most)..].join("\n")
}

/// Changes when the pieces of the entry would. `rest` is what else they depend on.
pub fn mark(entry: &Entry, rest: impl Hash) -> u64 {
    let mut hash = DefaultHasher::new();
    (rest, entry.open, mem::discriminant(&entry.block)).hash(&mut hash);
    match &entry.block {
        Block::User(text) | Block::Answer(text) | Block::Note(text) | Block::Error(text) => text.hash(&mut hash),
        Block::Thought { text, took, .. } => (text, took).hash(&mut hash),
        Block::Shell { command, output, state, summary, .. } => {
            (command, output, *state as u8, summary).hash(&mut hash);
        }
        Block::Step { name, target, state, summary, diff, draft } => {
            let draft = draft.as_ref().map(|draft| &draft.new);
            (name, target, *state as u8, summary, diff.is_some(), draft).hash(&mut hash);
        }
    }
    hash.finish()
}

/// The pieces of one entry.
pub fn of(entry: &Entry) -> Vec<Piece> {
    match &entry.block {
        Block::User(text) => vec![piece(PieceKind::User, text)],
        Block::Answer(text) => {
            let part = |part| match part {
                Part::Text(text) => Piece { rich: rich(&text), ..piece(PieceKind::Answer, &text) },
                Part::Code(code) => piece(PieceKind::Code, &code),
            };
            let mut pieces: Vec<Piece> = parts(text).into_iter().map(part).collect();
            if let Some(last) = pieces.last_mut() {
                last.end = true;
            }
            pieces
        }
        Block::Thought { text, took: None, .. } => {
            let skipped = text.chars().count().saturating_sub(THOUGHT_LETTERS);
            let text: String = text.chars().skip(skipped).collect();
            vec![piece(PieceKind::Note, text.trim())]
        }
        Block::Thought { text, took: Some(took), .. } => {
            let title = Piece { changes: true, ..piece(PieceKind::Step, &(t().thought_for)(&clock_time(*took))) };
            let text = entry.open.then(|| piece(PieceKind::Note, text.trim()));
            [title].into_iter().chain(text).collect()
        }
        Block::Shell { command, output, state, summary, .. } => {
            let long = output.lines().count() > SHORT_OUTPUT;
            let title = Piece {
                target: command.into(),
                result: summary.into(),
                color: color(*state),
                changes: long,
                ..piece(PieceKind::Step, "!")
            };
            let shown = if long && !entry.open { tail(output, SHORT_OUTPUT) } else { output.clone() };
            let output = (!shown.is_empty()).then(|| piece(PieceKind::Code, &shown));
            [title].into_iter().chain(output).collect()
        }
        Block::Step { name, target, state, summary, diff, draft } => {
            let step = Piece {
                target: target.into(),
                result: summary.into(),
                color: color(*state),
                changes: diff.is_some(),
                ..piece(PieceKind::Step, &step_name(name, *state))
            };
            let written = draft.as_ref().map(|draft| tail(&draft.new, LIVE_LINES)).filter(|text| !text.is_empty());
            [step].into_iter().chain(written.map(|text| piece(PieceKind::Code, &text))).collect()
        }
        Block::Note(text) => vec![piece(PieceKind::Note, text)],
        Block::Error(text) => vec![piece(PieceKind::Error, text)],
    }
}

/// The lines of a unified diff, with their numbers in the file.
pub fn diff(text: &str) -> Vec<DiffLine> {
    let line = |number: String, sign: &str, code: &str| DiffLine {
        number: number.into(),
        sign: sign.into(),
        code: code.replace('\t', "    ").into(),
        ..DiffLine::default()
    };
    let mut lines = Vec::new();
    let (mut old, mut new) = (0, 0);
    for written in text.lines().skip(2) {
        if written.starts_with("@@") {
            if !lines.is_empty() {
                lines.push(line(String::new(), "", "⋮"));
            }
            let start = |sign: char| -> usize {
                let from = written.split(sign).nth(1).unwrap_or_default();
                from.split([',', ' ']).next().and_then(|n| n.parse().ok()).unwrap_or(1)
            };
            (old, new) = (start('-'), start('+'));
            continue;
        }
        let (Some(sign @ ("+" | "-" | " ")), Some(code)) = (written.get(..1), written.get(1..)) else { continue };
        lines.push(line(if sign == "-" { old } else { new }.to_string(), sign, code));
        old += usize::from(sign != "+");
        new += usize::from(sign != "-");
    }
    lines
}

/// The parts of a change that waits for an answer, each with a title where it can be refused.
pub fn parts_of_diff(text: &str, refused: &[usize], title: impl Fn(usize, usize) -> String) -> Vec<DiffLine> {
    let lines = diff(text);
    let count = 1 + lines.iter().filter(|line| line.sign.is_empty()).count();
    if count == 1 {
        return lines;
    }
    let head = |part: usize| DiffLine {
        sign: "@".into(),
        code: title(part + 1, count).into(),
        part: part as i32,
        refused: refused.contains(&part),
        ..DiffLine::default()
    };
    let mut part = 0;
    let mut all = vec![head(0)];
    for line in lines {
        if line.sign.is_empty() {
            part += 1;
            all.push(head(part));
        } else {
            all.push(DiffLine { refused: refused.contains(&part), ..line });
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_is_apart_from_the_text() {
        let (text, code) = (|t: &str| Part::Text(t.into()), |t: &str| Part::Code(t.into()));
        assert_eq!(parts("Oi\n```rust\nfn a() {\n\n}\n```\nfim"), [text("Oi"), code("fn a() {\n\n}"), text("fim")]);
        assert_eq!(parts("Vai:\n```\nmeio"), [text("Vai:"), code("meio")]);
        assert_eq!(parts("## Título\ntexto"), [text("**Título**\n\ntexto")]);
        assert_eq!(parts("um\ndois\n\n\ntrês"), [text("um\ndois\n\n\u{a0}\n\ntrês")]);
        assert!(parts("\n\n").is_empty());
    }

    #[test]
    fn an_entry_is_drawn_again_only_when_it_changed() {
        let entry = |text: &str| Entry { block: Block::Answer(text.into()), lines: None, open: false };
        let mark = |entry: &Entry| mark(entry, (0, true));
        assert_eq!(mark(&entry("um")), mark(&Entry { lines: Some((80, Vec::new())), ..entry("um") }));
        assert_ne!(mark(&entry("um")), mark(&entry("um dois")));
        assert_ne!(mark(&entry("um")), mark(&Entry { open: true, ..entry("um") }));
        assert_ne!(mark(&entry("um")), mark(&Entry { block: Block::Note("um".into()), ..entry("um") }));
        assert_ne!(mark(&entry("um")), super::mark(&entry("um"), (0, false)));
    }

    #[test]
    fn code_in_a_sentence_is_understood() {
        assert_eq!(tinted("um `a_b` só"), "um <font color=\"#ffd9a0\">a\\_b</font> só");
        assert_eq!(tinted("sem ` par"), "sem ` par");
        for text in ["usa `Vec<T>` e `a * b * c`", "**RATE** e `x`", "- `/desfazer` volta\n- `[a](b)`"] {
            assert!(StyledText::from_markdown(&tinted(text)).is_ok(), "{text}");
        }
    }

    #[test]
    fn what_is_not_understood_does_not_spoil_the_rest() {
        let odd = "| a | b |\n|---|---|\n| 1 | <b>2</b> |";
        assert_eq!(rich(&format!("**um**\n\n{odd}\n\ndois")), {
            StyledText::from_markdown(&format!("**um**\n\n{}\n\ndois", plain(odd))).unwrap()
        });
    }

    #[test]
    fn lines_have_their_real_numbers() {
        let lines = diff("--- a\n+++ a\n@@ -9,3 +9,3 @@\n um\n-dois\n+DOIS\n três\n");
        let shown: Vec<String> = lines.iter().map(|l| format!("{}{}{}", l.number, l.sign, l.code)).collect();
        assert_eq!(shown, ["9 um", "10-dois", "10+DOIS", "11 três"]);
    }
}

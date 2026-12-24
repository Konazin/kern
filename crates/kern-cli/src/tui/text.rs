//! Turns text into lines that fit the screen.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::theme::{ACCENT, ADDED, GREEN, MUTED, PANEL, RED, REMOVED, TEXT, YELLOW, bold, span};

/// Breaks styled text at spaces, or in the middle of a word longer than the line.
pub fn wrap(spans: &[Span<'static>], width: usize) -> Vec<Line<'static>> {
    let width = width.max(1);
    let letters: Vec<(&str, Style, usize)> =
        spans.iter().flat_map(|s| s.content.graphemes(true).map(|letter| (letter, s.style, letter.width()))).collect();
    let mut lines = Vec::new();
    let (mut start, mut at, mut used, mut space) = (0, 0, 0, None);
    while at < letters.len() {
        let (letter, _, size) = letters[at];
        if letter == " " {
            space = Some(at);
        }
        if used + size > width && at > start {
            // The space where the line breaks belongs to neither side.
            let (end, next) = space.filter(|&s| s > start).map_or((at, at), |s| (s, s + 1));
            lines.push(join(&letters[start..end]));
            (start, at, used, space) = (next, next, 0, None);
            continue;
        }
        used += size;
        at += 1;
    }
    lines.push(join(&letters[start..]));
    lines
}

fn join(letters: &[(&str, Style, usize)]) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    for (letter, style, _) in letters {
        match spans.last_mut() {
            Some(last) if last.style == *style => last.content.to_mut().push_str(letter),
            _ => spans.push(Span::styled(letter.to_string(), *style)),
        }
    }
    Line::from(spans)
}

/// Text of a plain paragraph list, one per line of `text`.
pub fn plain(text: &str, width: usize, style: Style) -> Vec<Line<'static>> {
    text.lines().flat_map(|line| wrap(&[Span::styled(tabs(line), style)], width)).collect()
}

/// The part of Markdown that models really use in answers: code, bold, titles and lists.
pub fn markdown(text: &str, width: usize) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let mut code = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            code = !code;
            continue;
        }
        if code {
            lines.extend(code_lines(line, width));
        } else if let Some(title) = trimmed.strip_prefix('#') {
            lines.extend(wrap(&[bold(title.trim_start_matches('#').trim(), TEXT)], width));
        } else if let Some(item) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
            let indent = (line.len() - trimmed.len()).min(8);
            for (i, wrapped) in wrap(&inline(item), width.saturating_sub(indent + 2)).into_iter().enumerate() {
                let mark = if i == 0 { "• " } else { "  " };
                let mut spans = vec![span(" ".repeat(indent) + mark, ACCENT)];
                spans.extend(wrapped.spans);
                lines.push(Line::from(spans));
            }
        } else {
            lines.extend(wrap(&inline(line), width));
        }
    }
    lines
}

fn code_lines(line: &str, width: usize) -> Vec<Line<'static>> {
    let style = Style::new().fg(YELLOW).bg(PANEL);
    wrap(&[Span::styled(tabs(line), style)], width.saturating_sub(2))
        .into_iter()
        .map(|wrapped| {
            let rest = width.saturating_sub(wrapped.width() + 1);
            let mut spans = vec![Span::styled(" ", style)];
            spans.extend(wrapped.spans);
            spans.push(Span::styled(" ".repeat(rest), style));
            Line::from(spans)
        })
        .collect()
}

fn inline(line: &str) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut rest = line;
    let mut text = String::new();
    while let Some(letter) = rest.chars().next() {
        let marked = ["**", "`"].iter().find_map(|mark| {
            let inside = rest.strip_prefix(mark)?;
            let end = inside.find(mark).filter(|&end| end > 0)?;
            Some((*mark, &inside[..end], &inside[end + mark.len()..]))
        });
        if let Some((mark, inside, after)) = marked {
            spans.push(span(std::mem::take(&mut text), TEXT));
            spans.push(if mark == "`" { span(inside, YELLOW) } else { bold(inside, TEXT) });
            rest = after;
        } else {
            text.push(letter);
            rest = &rest[letter.len_utf8()..];
        }
    }
    spans.push(span(tabs(&text), TEXT));
    spans
}

/// Terminals and `ratatui` disagree about tabs, so none reaches the screen.
fn tabs(text: &str) -> String {
    text.replace('\t', "    ")
}

/// How many lines a unified diff adds and removes.
pub fn diff_size(diff: &str) -> (usize, usize) {
    let body = || diff.lines().skip(2);
    (body().filter(|l| l.starts_with('+')).count(), body().filter(|l| l.starts_with('-')).count())
}

/// A unified diff with line numbers. Long lines wrap, so nothing is approved without being seen.
pub fn diff(text: &str, width: usize) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let (mut old, mut new) = (0, 0);
    for line in text.lines().skip(2) {
        if line.starts_with("@@") {
            if !lines.is_empty() {
                lines.push(Line::from(span("   ⋮", MUTED)));
            }
            let start = |sign: char| -> usize {
                let from = line.split(sign).nth(1).unwrap_or_default();
                from.split([',', ' ']).next().and_then(|n| n.parse().ok()).unwrap_or(1)
            };
            (old, new) = (start('-'), start('+'));
            continue;
        }
        let Some(sign) = line.chars().next().filter(|c| "+- ".contains(*c)) else { continue };
        let (number, color, back) = match sign {
            '+' => (new, GREEN, Some(ADDED)),
            '-' => (old, RED, Some(REMOVED)),
            _ => (new, MUTED, None),
        };
        old += usize::from(sign != '+');
        new += usize::from(sign != '-');
        let code = Style::new().fg(if sign == ' ' { MUTED } else { TEXT });
        for (i, wrapped) in
            wrap(&[Span::styled(tabs(&line[1..]), code)], width.saturating_sub(8)).into_iter().enumerate()
        {
            let label = if i == 0 { format!("{number:>4} ") } else { " ".repeat(5) };
            let mut spans = vec![
                span(label, MUTED),
                Span::styled(format!("{sign} "), Style::new().fg(color).add_modifier(Modifier::BOLD)),
            ];
            spans.extend(wrapped.spans);
            let used: usize = spans.iter().map(Span::width).sum();
            spans.push(Span::raw(" ".repeat(width.saturating_sub(used))));
            let line = Line::from(spans);
            lines.push(if let Some(back) = back { line.style(Style::new().bg(back)) } else { line });
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(lines: &[Line]) -> Vec<String> {
        lines.iter().map(|line| line.to_string().trim_end().to_string()).collect()
    }

    #[test]
    fn text_wraps_at_words_and_splits_only_long_ones() {
        let lines = |text: &'static str, width| shown(&wrap(&[span(text, TEXT)], width));
        assert_eq!(lines("um dois três", 7), ["um dois", "três"]);
        assert_eq!(lines("abcdefgh ij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(lines("", 4), [""]);
        assert_eq!(lines("日本語", 4), ["日本", "語"]);
        assert_eq!(lines("ação", 1), ["a", "ç", "ã", "o"]);
    }

    #[test]
    fn markdown_keeps_the_text_and_drops_the_marks() {
        let text = "## Título\n**Forte** e `código` com 2 ** 3\n- item\n```py\n\tx = 1\n```";
        assert_eq!(shown(&markdown(text, 40)), ["Título", "Forte e código com 2 ** 3", "• item", "     x = 1"]);
    }

    #[test]
    fn diffs_show_the_real_line_numbers() {
        let text = "--- a\n+++ a\n@@ -9,3 +9,3 @@\n um\n-dois\n+DOIS\n três\n";
        assert_eq!(shown(&diff(text, 40)), ["   9   um", "  10 - dois", "  10 + DOIS", "  11   três"]);
        assert_eq!(diff_size(text), (1, 1));
    }
}

//! Turns text into lines that fit the screen.

use std::ops::Range;

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::highlight::Highlighter;
use super::theme::{ACCENT, ADDED, GREEN, LINE, MUTED, PANEL, RED, REMOVED, TEXT, YELLOW, bold, span};

/// A line on the screen, and what of it is text that a person would want to copy.
#[derive(Clone, Debug, Default)]
pub struct Row {
    pub line: Line<'static>,
    /// Columns where the text starts and ends. Marks, numbers and filling stay outside.
    start: u16,
    end: u16,
    /// It goes on with the text of the row above, which was only broken to fit.
    pub joined: bool,
}

impl From<Line<'static>> for Row {
    fn from(line: Line<'static>) -> Self {
        Self { start: 0, end: line.width() as u16, line, joined: false }
    }
}

impl Row {
    /// Puts something before the text.
    fn after(mut self, marks: impl IntoIterator<Item = Span<'static>>) -> Self {
        let marks: Vec<Span> = marks.into_iter().collect();
        let width = marks.iter().map(Span::width).sum::<usize>() as u16;
        self.line.spans.splice(0..0, marks);
        self.start += width;
        self.end += width;
        self
    }

    pub fn indent(self, by: usize, style: Style) -> Self {
        self.after([Span::styled(" ".repeat(by), style)])
    }

    /// Gives a background to the whole width.
    pub fn fill(mut self, width: usize, style: Style) -> Self {
        let rest = width.saturating_sub(self.line.width());
        self.line.push_span(Span::raw(" ".repeat(rest)));
        self.line = self.line.style(style);
        self
    }

    /// The part of a selection that is text, as columns.
    pub fn selected(&self, from: u16, to: u16) -> Range<u16> {
        from.max(self.start)..to.min(self.end).max(from.max(self.start))
    }

    fn text(&self, columns: Range<u16>) -> String {
        let mut at = 0;
        let mut text = String::new();
        for letter in self.line.spans.iter().flat_map(|span| span.content.graphemes(true)) {
            if columns.contains(&at) {
                text.push_str(letter);
            }
            at += letter.width() as u16;
        }
        text
    }

    /// The word under a column, or the space between two.
    pub fn word(&self, column: u16) -> Range<u16> {
        let mut at = 0;
        let mut found: Option<(Range<u16>, bool)> = None;
        for letter in self.line.spans.iter().flat_map(|span| span.content.graphemes(true)) {
            let next = at + letter.width() as u16;
            // Paths and names of the code are taken whole.
            let part = letter.chars().all(|c| c.is_alphanumeric() || "_-./\\~@".contains(c));
            match &mut found {
                Some((range, kind)) if *kind == part => range.end = next,
                Some((range, _)) if range.contains(&column) => break,
                _ => found = Some((at..next, part)),
            }
            at = next;
        }
        found.map_or(column..column, |(range, _)| self.selected(range.start, range.end))
    }
}

/// The text of a selection. Lines that were broken to fit become one again.
pub fn copy<'a>(rows: impl Iterator<Item = (Option<&'a Row>, u16, u16)>) -> String {
    let mut text = String::new();
    for (index, (row, from, to)) in rows.enumerate() {
        let row_text = row.map(|row| row.text(row.selected(from, to))).unwrap_or_default();
        if index > 0 && !row.is_some_and(|row| row.joined) {
            text.truncate(text.trim_end_matches(' ').len());
            text.push('\n');
        }
        text += &row_text;
    }
    text.truncate(text.trim_end_matches(' ').len());
    text
}

/// Breaks styled text at spaces, or in the middle of a word longer than the line.
pub fn wrap(spans: &[Span<'static>], width: usize) -> Vec<Row> {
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
            // The space where the line breaks stays at its end, where nobody sees it, to be there in a copy.
            let next = space.filter(|&s| s > start).map_or(at, |s| s + 1);
            lines.push(join(&letters[start..next]));
            (start, at, used, space) = (next, next, 0, None);
            continue;
        }
        used += size;
        at += 1;
    }
    lines.push(join(&letters[start..]));
    let row = |(index, line)| Row { joined: index > 0, ..Row::from(line) };
    lines.into_iter().enumerate().map(row).collect()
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
pub fn plain(text: &str, width: usize, style: Style) -> Vec<Row> {
    text.lines().flat_map(|line| wrap(&[Span::styled(tabs(line), style)], width)).collect()
}

/// The part of Markdown that models really use in answers: code, bold, titles, lists and tables.
pub fn markdown(text: &str, width: usize) -> Vec<Row> {
    let mut lines = Vec::new();
    let mut code: Option<Highlighter> = None;
    let mut source = text.lines().peekable();
    while let Some(line) = source.next() {
        let trimmed = line.trim_start();
        if let Some(language) = trimmed.strip_prefix("```") {
            code = if code.is_some() { None } else { Some(Highlighter::new(language)) };
            continue;
        }
        if let Some(code) = &mut code {
            lines.extend(code_lines(&tabs(line), code, width));
        } else if let Some(sides) = source.peek().and_then(|next| table_sides(line, next)) {
            source.next();
            let mut cells = vec![table_cells(line)];
            while let Some(row) = source.next_if(|row| row.contains('|')) {
                cells.push(table_cells(row));
            }
            lines.extend(table(&cells, &sides, width));
        } else if let Some(title) = trimmed.strip_prefix('#') {
            lines.extend(wrap(&[bold(title.trim_start_matches('#').trim(), TEXT)], width));
        } else if let Some(item) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
            let indent = (line.len() - trimmed.len()).min(8);
            for (i, wrapped) in wrap(&inline(item), width.saturating_sub(indent + 2)).into_iter().enumerate() {
                let mark = if i == 0 { "• " } else { "  " };
                lines.push(wrapped.after([span(" ".repeat(indent) + mark, ACCENT)]));
            }
        } else {
            lines.extend(wrap(&inline(line), width));
        }
    }
    lines
}

/// Whether each column goes to the right, when these two lines start a table.
fn table_sides(titles: &str, marks: &str) -> Option<Vec<bool>> {
    let marks = table_cells(marks);
    let divides = |mark: &String| mark.contains('-') && mark.chars().all(|letter| "-: ".contains(letter));
    let starts = titles.contains('|') && marks.iter().all(divides) && marks.len() == table_cells(titles).len();
    starts.then(|| marks.iter().map(|mark| mark.ends_with(':') && !mark.starts_with(':')).collect())
}

/// The cells of a line. A `|` in code or after a `\` is part of the text.
fn table_cells(line: &str) -> Vec<String> {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let mut cells = vec![String::new()];
    let (mut code, mut escaped) = (false, false);
    for letter in line.chars() {
        let cell = cells.last_mut().unwrap();
        match letter {
            '|' if escaped => {
                cell.pop();
                cell.push('|');
            }
            '|' if !code => cells.push(String::new()),
            _ => cell.push(letter),
        }
        code ^= letter == '`';
        escaped = letter == '\\';
    }
    // The one that closes the line opens no cell.
    if cells.len() > 1 && cells.last().is_some_and(|cell| cell.trim().is_empty()) {
        cells.pop();
    }
    cells.iter().map(|cell| cell.trim().to_string()).collect()
}

/// A column narrower than this says nothing.
const NARROWEST: usize = 6;

fn table(cells: &[Vec<String>], right: &[bool], width: usize) -> Vec<Row> {
    let columns = right.len();
    let styled = |row: usize, column: usize| -> Vec<Span<'static>> {
        let text = cells[row].get(column).map_or("", String::as_str);
        if row == 0 { inline(text).into_iter().map(|part| part.patch_style(BOLD)).collect() } else { inline(text) }
    };
    let size = |spans: &[Span]| spans.iter().map(Span::width).sum::<usize>();
    let mut widths: Vec<usize> = (0..columns)
        .map(|column| (0..cells.len()).map(|row| size(&styled(row, column))).max().unwrap_or(0).max(1))
        .collect();
    let room = width.saturating_sub(3 * (columns - 1));
    if room < widths.iter().map(|size| (*size).min(NARROWEST)).sum() {
        // It does not fit side by side: each line of the table becomes a list.
        let mut rows = Vec::new();
        for row in 1..cells.len() {
            for column in 0..columns {
                let title = Span::raw(": ").patch_style(BOLD);
                rows.extend(wrap(&[styled(0, column), vec![title], styled(row, column)].concat(), width));
            }
            if row + 1 < cells.len() {
                rows.push(Row::default());
            }
        }
        return rows;
    }
    while widths.iter().sum::<usize>() > room {
        *widths.iter_mut().max().unwrap() -= 1;
    }
    let mut rows = Vec::new();
    for row in 0..cells.len() {
        let parts: Vec<Vec<Row>> = (0..columns).map(|column| wrap(&styled(row, column), widths[column])).collect();
        for height in 0..parts.iter().map(Vec::len).max().unwrap_or(0) {
            let mut spans = Vec::new();
            for (column, part) in parts.iter().enumerate() {
                let mut line = part.get(height).map(|row| row.line.spans.clone()).unwrap_or_default();
                // The space where it was broken would push a column aside.
                if let Some(last) = line.last_mut() {
                    last.content = last.content.trim_end().to_string().into();
                }
                let rest = Span::raw(" ".repeat(widths[column].saturating_sub(size(&line))));
                if column > 0 {
                    spans.push(span(" │ ", LINE));
                }
                if right[column] {
                    line.insert(0, rest);
                } else {
                    line.push(rest);
                }
                spans.extend(line);
            }
            rows.push(Row::from(Line::from(spans)));
        }
        if row == 0 {
            let bars: Vec<String> = widths.iter().map(|size| "─".repeat(*size)).collect();
            rows.push(Row::from(Line::from(span(bars.join("─┼─"), LINE))));
        }
    }
    rows
}

const BOLD: Style = Style::new().add_modifier(Modifier::BOLD);

fn code_lines(line: &str, code: &mut Highlighter, width: usize) -> Vec<Row> {
    let style = Style::new().fg(YELLOW).bg(PANEL);
    let spans: Vec<Span> =
        code.line(line).into_iter().map(|(text, color)| Span::styled(text.to_string(), style.fg(color))).collect();
    wrap(&spans, width.saturating_sub(2))
        .into_iter()
        .map(|wrapped| wrapped.indent(1, style).fill(width, style))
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
pub fn diff(text: &str, width: usize) -> Vec<Row> {
    let mut lines = Vec::new();
    let (mut old, mut new) = (0, 0);
    for line in text.lines().skip(2) {
        if line.starts_with("@@") {
            if !lines.is_empty() {
                lines.push(Row::default().after([span("   ⋮", MUTED)]));
            }
            let start = |sign: char| -> usize {
                let from = line.split(sign).nth(1).unwrap_or_default();
                from.split([',', ' ']).next().and_then(|n| n.parse().ok()).unwrap_or(1)
            };
            (old, new) = (start('-'), start('+'));
            continue;
        }
        let Some(sign) = line.chars().next().filter(|c| "+- ".contains(*c)) else { continue };
        let number = if sign == '-' { old } else { new };
        old += usize::from(sign != '+');
        new += usize::from(sign != '-');
        lines.extend(changed_line(sign, Some(number), &line[1..], width));
    }
    lines
}

fn changed_line(sign: char, number: Option<usize>, text: &str, width: usize) -> Vec<Row> {
    let (color, back) = match sign {
        '+' => (GREEN, Style::new().bg(ADDED)),
        '-' => (RED, Style::new().bg(REMOVED)),
        _ => (MUTED, Style::new()),
    };
    let code = Style::new().fg(if sign == ' ' { MUTED } else { TEXT });
    let number = number.map(|number| number.to_string()).unwrap_or_default();
    let rows = wrap(&[Span::styled(tabs(text), code)], width.saturating_sub(8)).into_iter().enumerate();
    rows.map(|(i, row)| {
        let label = if i == 0 { format!("{number:>4} ") } else { " ".repeat(5) };
        let sign = Span::styled(format!("{sign} "), Style::new().fg(color).add_modifier(Modifier::BOLD));
        row.after([span(label, MUTED), sign]).fill(width, back)
    })
    .collect()
}

/// The end of a change that is still being written, in at most this many rows. What is replaced comes first, and only a
/// new file has numbers, because the place of an edit is not known yet.
pub fn draft(old: &str, new: &str, new_file: bool, width: usize, most: usize) -> Vec<Row> {
    let old: Vec<(char, Option<usize>, &str)> = old.lines().map(|line| ('-', None, line)).collect();
    let new = new.lines().enumerate().map(|(i, line)| ('+', new_file.then_some(i + 1), line));
    let all: Vec<_> = old.into_iter().chain(new).collect();
    let rows = all[all.len().saturating_sub(most)..].iter();
    let mut rows: Vec<Row> = rows.flat_map(|&(sign, number, line)| changed_line(sign, number, line, width)).collect();
    rows.drain(..rows.len().saturating_sub(most));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(lines: &[Row]) -> Vec<String> {
        lines.iter().map(|row| row.line.to_string().trim_end().to_string()).collect()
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
    fn tables_fit_the_screen() {
        let text = "Veja:\n\n| Nome | Preço |\n|:--|--:|\n| `a|b` | 5 |\n| um nome comprido | 1000 |\n\nfim";
        let wide = [
            "Veja:",
            "",
            "Nome             │ Preço",
            "─────────────────┼──────",
            "a|b              │     5",
            "um nome comprido │  1000",
            "",
            "fim",
        ];
        assert_eq!(shown(&markdown(text, 40)), wide);
        let narrow =
            ["Nome       │ Preço", "───────────┼──────", "a|b        │     5", "um nome    │  1000", "comprido   │"];
        assert_eq!(shown(&markdown(text, 18))[2..7], narrow);
        assert_eq!(shown(&markdown(text, 9))[2..4], ["Nome: a|b", "Preço: 5"]);
        assert!((1..60).all(|width| shown(&markdown(text, width)).iter().all(|row| row.width() <= width.max(2))));
        assert_eq!(shown(&markdown("a | b\n- c", 40)), ["a | b", "• c"]);
    }

    #[test]
    fn diffs_show_the_real_line_numbers() {
        let text = "--- a\n+++ a\n@@ -9,3 +9,3 @@\n um\n-dois\n+DOIS\n três\n";
        assert_eq!(shown(&diff(text, 40)), ["   9   um", "  10 - dois", "  10 + DOIS", "  11   três"]);
        assert_eq!(diff_size(text), (1, 1));
    }

    /// Everything between two points: the first and the last row, and a column in each.
    fn copied(rows: &[Row], from: (usize, u16), to: (usize, u16)) -> String {
        copy(
            rows.iter().enumerate().take(to.0 + 1).skip(from.0).map(|(i, row)| {
                (Some(row), if i == from.0 { from.1 } else { 0 }, if i == to.0 { to.1 } else { u16::MAX })
            }),
        )
    }

    #[test]
    fn a_copy_has_the_text_and_not_the_screen() {
        let text = "um parágrafo que quebra\n\n```\nfn a() {}\n    b();\n```\n- item";
        let rows = markdown(text, 14);
        assert!(rows.len() == 6, "the paragraph takes two rows");
        assert_eq!(copied(&rows, (0, 0), (rows.len() - 1, 99)), "um parágrafo que quebra\n\nfn a() {}\n    b();\nitem");
        let rows = diff("--- a\n+++ a\n@@ -9,2 +9,2 @@\n um\n-dois\n+DOIS\n", 40);
        assert_eq!(copied(&rows, (0, 0), (2, 99)), "um\ndois\nDOIS");
        assert_eq!(copied(&rows, (1, 8), (2, 9)), "ois\nDO");
    }

    #[test]
    fn a_double_click_takes_the_word_or_the_path() {
        let row = &wrap(&[span("abre src/main.rs, ação", TEXT)], 40)[0];
        for (column, word) in [(0, "abre"), (8, "src/main.rs"), (16, ", "), (20, "ação")] {
            assert_eq!(row.text(row.word(column)), word);
        }
    }

    #[test]
    fn a_draft_shows_its_end() {
        assert_eq!(shown(&draft("", "a\nb\nc", true, 40, 2)), ["   2 + b", "   3 + c"]);
        assert_eq!(shown(&draft("velho", "novo", false, 40, 5)), ["     - velho", "     + novo"]);
    }
}

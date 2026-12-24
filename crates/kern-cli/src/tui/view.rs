//! Draws the screen from [`App`]. Nothing here changes what the program does, only how it looks.

use std::time::Duration;

use kern_tools::Approval;
use ratatui::Frame;
use ratatui::layout::{Constraint, Flex, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block as Box, BorderType, Clear, Padding, Paragraph};
use unicode_width::UnicodeWidthStr;

use super::app::{App, Block, Choice, Entry, Hit, Question, StepState, Work};
use super::art::{self, Hole, Mood};
use super::picker::{Kind, Picker};
use super::tabs::{Mark, Signal};
use super::theme::{ACCENT, BG, GREEN, LINE, MUTED, PANEL, RAISED, RED, TEXT, YELLOW, bold, span};
use super::worker::Level;
use super::{Clock, star, text};
use crate::language::t;
use crate::projects;

/// One full turn of the disk.
const TURN: Duration = Duration::from_secs(2);
const STAR_TURN: Duration = Duration::from_secs(3);
/// Rows of the message box before it scrolls.
const INPUT_ROWS: usize = 6;

pub fn draw(frame: &mut Frame, app: &mut App, marks: &[Mark], current: usize, clock: Clock) {
    let area = frame.area();
    app.hits.clear();
    frame.render_widget(Box::new().style(Style::new().bg(BG).fg(TEXT)), area);
    if area.width < 40 || area.height < 12 {
        frame.render_widget(Paragraph::new(span(t().larger_window, MUTED)).centered(), area);
        return;
    }
    let turn = |clock: Duration, turn: Duration| clock.as_secs_f32() / turn.as_secs_f32() % 1.0;
    let time = turn(clock.hole, TURN);
    let (rows, cursor) = app.editor.rows(column(area).width as usize - 6);
    let shown = rows.len().min(INPUT_ROWS);
    let queue = u16::from(app.queued.is_some()) + u16::from(app.coming.is_some());
    let [body, bottom] =
        Layout::vertical([Constraint::Fill(1), Constraint::Length(shown as u16 + 4 + queue)]).areas(area);
    let short = app.at_home() || body.height < 24 || body.width < 70;
    let [top, rest] =
        Layout::vertical([Constraint::Length(if short { 3 } else { 8 }), Constraint::Fill(1)]).areas(body);
    header(frame, app, top, time, turn(clock.star, STAR_TURN), short);
    tabs(frame, app, marks, current, row(column(area), 0, 1));
    if app.at_home() {
        home(frame, app, rest, time);
    } else {
        work(frame, app, rest);
    }
    composer(frame, app, bottom, &rows, cursor, shown);
    if let Some(picker) = &app.picker {
        search(frame, picker, &mut app.hits);
    }
}

fn row(area: Rect, y: u16, height: u16) -> Rect {
    Rect::new(area.x, area.y + y, area.width, height).intersection(area)
}

/// The middle column: very long lines are tiring on a wide screen.
fn column(area: Rect) -> Rect {
    let width = area.width.saturating_sub(6).min(100);
    Rect::new(area.x + (area.width - width) / 2, area.y, width, area.height)
}

/// Text on both ends of a line. The left side gives way when they do not fit.
fn two_sides(frame: &mut Frame, area: Rect, left: Line, right: Line) {
    let width = (right.width() as u16).min(area.width);
    let [left_area, right_area] = Layout::horizontal([Constraint::Fill(1), Constraint::Length(width)]).areas(area);
    frame.render_widget(left, left_area);
    frame.render_widget(right, right_area);
}

/// Clears the drawing behind a text, keeping only its background.
fn erase(frame: &mut Frame, area: Rect) {
    for position in area.intersection(frame.area()).positions() {
        frame.buffer_mut()[position].set_char(' ');
    }
}

// -------------------------------------------------------------------- opening screen

fn home(frame: &mut Frame, app: &mut App, body: Rect, time: f32) {
    let names: Vec<String> = app.recent().iter().map(|session| session.title.clone()).collect();
    let count = names.len() as u16;
    let room = f32::from(body.height.saturating_sub(count + 1));
    let zoom = (f32::from(body.width) / art::WIDTH).min(room / art::HEIGHT).clamp(0.4, 1.6);
    // The hole and the list are one block, in the middle of the free space.
    let [scene, _, list] = Layout::vertical([
        Constraint::Length((art::HEIGHT * zoom) as u16),
        Constraint::Length(1),
        Constraint::Length(count),
    ])
    .flex(Flex::Center)
    .areas(body);
    let middle = (f32::from(body.width) / 2.0, f32::from(scene.y - body.y) + art::CENTER.1 * zoom / 2.0);
    let shadow = art::paint(frame.buffer_mut(), body, middle.0, middle.1, zoom, Hole { time, mood: Mood::Thinking });
    let [name] =
        Layout::horizontal([Constraint::Length(7)]).flex(Flex::Center).areas(Rect { y: shadow, height: 1, ..body });
    frame.render_widget(Line::from(bold("k e r n", TEXT)), name);

    let width = names.iter().map(|name| Span::raw(name).width()).max().unwrap_or(0) as u16 + 4;
    let [list] = Layout::horizontal([Constraint::Length(width.min(body.width))]).flex(Flex::Center).areas(list);
    for (i, name) in names.into_iter().enumerate() {
        let area = row(list, i as u16, 1);
        erase(frame, area);
        let chosen = i == app.home_choice && app.editor.is_empty();
        if chosen {
            frame.render_widget(Box::new().style(Style::new().bg(RAISED)), area);
        }
        let mark = if chosen { bold("› ", ACCENT) } else { span("  ", MUTED) };
        frame.render_widget(Line::from(vec![mark, span(name, if chosen { TEXT } else { MUTED })]), area);
        app.hits.push((area, Hit::Recent(i)));
    }
}

// -------------------------------------------------------------------- conversation

fn work(frame: &mut Frame, app: &mut App, rest: Rect) {
    let area = column(rest);
    let card = app.question.as_mut().map(|question| {
        let lines = question_lines(question, area.width as usize - 2);
        // The conversation keeps at least a third of the space, so the reason for the edit stays visible.
        let height = (lines.len() as u16 + 4).min((rest.height * 2 / 3).max(7)).min(rest.height);
        (question, lines, height)
    });
    let height = card.as_ref().map_or(0, |(.., height)| *height);
    let [talk, bottom] = Layout::vertical([Constraint::Fill(1), Constraint::Length(height)]).areas(area);
    if let Some((question, lines, _)) = card {
        ask(frame, question, &mut app.hits, lines, bottom);
    }
    // An empty line keeps the conversation apart from what comes below.
    conversation(frame, app, Rect { height: talk.height.saturating_sub(1), ..talk });
}

// -------------------------------------------------------------------- top bar

/// Where the project is, its star and what the agent is doing.
fn header(frame: &mut Frame, app: &mut App, area: Rect, time: f32, star_time: f32, short: bool) {
    const HOLE: u16 = 34;
    let info = &app.info;
    let state = match &app.work {
        _ if app.question.is_some() => span(t().waiting_for_you, YELLOW),
        Work::Idle => span(t().ready, MUTED),
        Work::Failed => span(t().went_wrong, RED),
        Work::Busy { what, since } => match since.elapsed().as_secs() {
            seconds @ ..60 => span(format!("{what} · {seconds}s"), ACCENT),
            seconds => span(format!("{what} · {}min{:02}s", seconds / 60, seconds % 60), ACCENT),
        },
    };
    // Until git answers, its place stays empty.
    let git = app.git.as_ref().map(|git| (star::Stage::of(git.as_ref()), star::facts(git.as_ref())));
    let branch = app.git.iter().flatten().map(|git| git.branch.clone()).next().unwrap_or_default();
    let column = column(area);
    if short {
        let line = row(column, 1, 1);
        let mut left = Vec::new();
        let mut star_size = 0;
        if let Some((stage, facts)) = &git {
            let (symbol, color) = stage.symbol();
            left.push(bold(format!("{symbol} "), color));
            star_size = 2;
            let room = usize::from(line.width).saturating_sub(state.width() + 4);
            let name = info.project.width() + branch.width() + 4;
            let fact = &facts[0];
            let place = projects::place(&info.root, room.saturating_sub(name + fact.0.width() + 2).min(40));
            if place.chars().count() > 1 {
                left.push(span(format!("{place}{}", std::path::MAIN_SEPARATOR), MUTED));
            }
            left.push(bold(info.project.clone(), TEXT));
            if !branch.is_empty() {
                left.push(span(format!("  {branch}"), TEXT));
            }
            left.push(span(format!("  {}", fact.0), fact.1));
        } else {
            left.push(bold(info.project.clone(), TEXT));
        }
        let state = if app.at_home() { Span::raw("") } else { state };
        two_sides(frame, line, Line::from(left), Line::from(vec![Span::raw("  "), state]));
        app.hits.push((Rect { width: star_size, ..line }, Hit::Star));
        return;
    }

    // The first row belongs to the tabs.
    let area = Rect { y: area.y + 1, height: area.height - 1, ..area };
    // The more context in use, the bigger the hole.
    let used = app.context.map_or(0.0, |(used, window)| (used as f32 / window.max(1) as f32).min(1.0));
    let scene = Rect::new(column.right().saturating_sub(HOLE), area.y, HOLE, 7).intersection(area);
    let zoom = 0.17 + 0.19 * used;
    art::paint(frame.buffer_mut(), scene, 17.0, 3.3, zoom, Hole { time, mood: app.mood() });

    let room = column.width - scene.width;
    let model = Line::from(span((info.about)().0, MUTED));
    let put = |frame: &mut Frame, x: u16, y: u16, width: u16, line: Line| {
        frame.render_widget(line, Rect::new(column.x + x, area.y + y, width, 1));
    };
    // The star goes between the project and the hole, or before the project when there is less room.
    let wide = room >= 56;
    let star_x = if wide { room - star::WIDTH - 22 } else { 0 };
    let after_star = star_x + star::WIDTH + 1;
    let (text_x, text_width) = if wide { (0, star_x - 1) } else { (after_star, room - after_star) };
    let mut name = Line::from(bold(info.project.clone(), TEXT));
    if !wide {
        name.push_span(span(format!("  {branch}"), TEXT));
    }
    put(frame, text_x, 1, text_width, name);
    let place = projects::place(&info.root, text_width.into());
    put(frame, text_x, 2, text_width, Line::from(span(place, MUTED)));
    put(frame, text_x, 5, text_width, Line::from(state));
    if wide {
        put(frame, text_x, 3, text_width, model);
    }
    let Some((stage, facts)) = git else { return };
    let place = Rect::new(column.x + star_x, area.y + 1, star::WIDTH, star::HEIGHT);
    star::paint(frame.buffer_mut(), place, stage, star_time);
    let width = if wide { 21 } else { text_width };
    let mut y = if wide { 2 } else { 3 };
    if wide && !branch.is_empty() {
        put(frame, after_star, y, width, Line::from(bold(branch, TEXT)));
        y += 1;
    }
    for (text, color) in facts.into_iter().take(if wide { 3 } else { 2 }) {
        put(frame, after_star, y, width, Line::from(span(text, color)));
        y += 1;
    }
    app.hits.push((Rect { width: star::WIDTH + 1 + width, ..place }, Hit::Star));
}

fn tabs(frame: &mut Frame, app: &mut App, marks: &[Mark], current: usize, area: Rect) {
    const LONGEST: usize = 20;
    const NEW: u16 = 3;
    let close = if marks.len() > 1 { 2 } else { 0 };
    let name = |mark: &Mark| {
        let long = mark.name.chars().count() > LONGEST;
        if long { mark.name.chars().take(LONGEST - 1).chain(['…']).collect() } else { mark.name.clone() }
    };
    let size = |index: usize| {
        let star = if star_of(&marks[index]).is_some() { 2 } else { 0 };
        (name(&marks[index]).width() + 2 + star) as u16 + if index == current { close } else { 0 }
    };
    // When they do not fit, the ones around the current tab stay, and arrows tell of the others.
    let room = area.width.saturating_sub(NEW + 6);
    let (mut first, mut last) = (current, current);
    let mut used = size(current);
    loop {
        if last + 1 < marks.len() && used + size(last + 1) <= room {
            last += 1;
            used += size(last);
        } else if first > 0 && used + size(first - 1) <= room {
            first -= 1;
            used += size(first);
        } else {
            break;
        }
    }
    let mut x = area.x;
    let mut put = |frame: &mut Frame, hits: &mut Vec<(Rect, Hit)>, line: Line, hit: Hit| {
        let place = Rect::new(x, area.y, line.width() as u16, 1).intersection(area);
        frame.render_widget(line, place);
        hits.push((place, hit));
        x += place.width;
    };
    // An arrow borrows the star of a hidden tab, so no call for attention is lost.
    let arrow = |hidden: &[Mark], arrow: &str| {
        let star = hidden.iter().filter(|mark| mark.signal != Signal::Working).find_map(star_of);
        let (symbol, color) = star.unwrap_or((arrow, MUTED));
        Line::from(span(format!(" {symbol} "), color))
    };
    if first > 0 {
        put(frame, &mut app.hits, arrow(&marks[..first], "‹"), Hit::Tab(first - 1));
    }
    for (index, mark) in marks.iter().enumerate().take(last + 1).skip(first) {
        let chosen = index == current;
        let mut line = vec![Span::raw(" ")];
        line.extend(star_of(mark).map(|(symbol, color)| bold(format!("{symbol} "), color)));
        line.push(if chosen { bold(name(mark), TEXT) } else { span(name(mark), MUTED) });
        line.push(Span::raw(" "));
        let style = Style::new().bg(if chosen { RAISED } else { BG });
        put(frame, &mut app.hits, Line::from(line).style(style), Hit::Tab(index));
        if chosen && close > 0 {
            put(frame, &mut app.hits, Line::from(span("× ", MUTED)).style(style), Hit::CloseTab);
        }
    }
    if last + 1 < marks.len() {
        put(frame, &mut app.hits, arrow(&marks[last + 1..], "›"), Hit::Tab(last + 1));
    }
    put(frame, &mut app.hits, Line::from(span(" + ", ACCENT)), Hit::NewTab);
}

/// The little star of a tab, if it has something to say.
fn star_of(mark: &Mark) -> Option<(&'static str, Color)> {
    const TWINKLE: [&str; 2] = ["✦", "✶"];
    let symbol = mark.twinkle.map_or("✦", |time| TWINKLE[time.as_millis() as usize / 400 % TWINKLE.len()]);
    match mark.signal {
        Signal::Quiet => None,
        Signal::Working => Some(("·", ACCENT)),
        Signal::Waiting => Some((symbol, YELLOW)),
        Signal::Done => Some((symbol, GREEN)),
        Signal::Failed => Some((symbol, RED)),
    }
}

// -------------------------------------------------------------------- conversation

fn conversation(frame: &mut Frame, app: &mut App, area: Rect) {
    let mut lines: Vec<Line> = Vec::new();
    // First line and size of each step with changes.
    let mut steps = Vec::new();
    let mut after_step = false;
    for (index, entry) in app.entries.iter_mut().enumerate() {
        let new = match entry.lines.take() {
            Some((width, lines)) if width == area.width => lines,
            _ => block_lines(entry, area.width as usize),
        };
        let is_step = matches!(entry.block, Block::Step { .. });
        if !lines.is_empty() && !(is_step && after_step) {
            lines.push(Line::default());
        }
        if matches!(entry.block, Block::Step { diff: Some(_), .. }) {
            steps.push((index, lines.len(), new.len()));
        }
        lines.extend(new.iter().cloned());
        entry.lines = Some((area.width, new));
        after_step = is_step;
    }
    let height = area.height as usize;
    let hidden = lines.len().saturating_sub(height);
    if let Some((index, row)) = app.anchor.take()
        && let Some((_, start, _)) = steps.iter().find(|(step, ..)| *step == index)
    {
        let row = row.saturating_sub(area.y.into()).min(height.saturating_sub(1));
        app.scroll = hidden.saturating_sub(start.saturating_sub(row));
    } else if app.scroll > 0 {
        // New lines must not push away what the person is reading.
        app.scroll += lines.len().saturating_sub(app.total_lines);
    }
    app.total_lines = lines.len();
    app.scroll = app.scroll.min(hidden);
    let first = hidden - app.scroll;
    frame.render_widget(Paragraph::new(lines.into_iter().skip(first).take(height).collect::<Vec<_>>()), area);
    for (index, start, size) in steps {
        let (top, bottom) = (start.max(first) - first, (start + size).min(first + height).saturating_sub(first));
        if top < bottom {
            app.hits.push((row(area, top as u16, (bottom - top) as u16), Hit::Changes(index)));
        }
    }
    if app.scroll > 0 && area.height > 0 {
        let label = format!(" {} (Esc) ", (t().more_below)(app.scroll));
        let width = (Span::raw(&label).width() as u16).min(area.width);
        let place = Rect::new(area.right() - width, area.bottom() - 1, width, 1);
        frame.render_widget(Clear, place);
        frame.render_widget(Line::from(span(label, TEXT)).style(Style::new().bg(RAISED)), place);
        app.hits.push((place, Hit::Bottom));
    }
}

fn block_lines(entry: &Entry, width: usize) -> Vec<Line<'static>> {
    match &entry.block {
        Block::User(message) => {
            let panel = Style::new().bg(PANEL);
            let mut lines = vec![Line::default()];
            lines.extend(text::plain(message, width.saturating_sub(4), Style::new().fg(TEXT)));
            lines.push(Line::default());
            let fill = |line: Line<'static>| {
                let rest = width.saturating_sub(line.width() + 2);
                let mut spans = vec![Span::raw("  ")];
                spans.extend(line.spans);
                spans.push(Span::raw(" ".repeat(rest)));
                Line::from(spans).style(panel)
            };
            lines.into_iter().map(fill).collect()
        }
        Block::Answer(answer) => text::markdown(answer.trim_end(), width),
        Block::Note(note) => text::plain(note, width, Style::new().fg(MUTED)),
        Block::Error(error) => text::plain(&format!("✗ {error}"), width, Style::new().fg(RED)),
        Block::Step { name, target, state, summary, diff } => {
            let (mark, color) = match state {
                StepState::Running => ("●", ACCENT),
                StepState::Done => ("✓", GREEN),
                StepState::Denied => ("–", YELLOW),
                StepState::Failed => ("✗", RED),
            };
            let mut spans = vec![span(format!("{mark} "), color), span(step_name(name, *state), TEXT)];
            if !target.is_empty() {
                spans.push(span(format!("  {target}"), MUTED));
            }
            // The name already says that it was done.
            if !summary.is_empty()
                && !(matches!(name.as_str(), "edit_file" | "git_commit") && *state == StepState::Done)
            {
                spans.push(span(format!("  {summary}"), if *state == StepState::Done { MUTED } else { color }));
            }
            if let Some(diff) = diff {
                let (added, removed) = text::diff_size(diff);
                spans.extend([span(format!("  +{added}"), GREEN), span(format!(" −{removed}"), RED)]);
                let hint = if entry.open { "  ▾".into() } else { format!("  ▸ {}", t().see_changes) };
                spans.push(span(hint, ACCENT));
            }
            let mut lines = text::wrap(&spans, width);
            if let Some(diff) = diff.as_ref().filter(|_| entry.open) {
                let indent = |line: Line<'static>| {
                    let mut spans = vec![Span::styled("  ", Style::new().bg(BG))];
                    let style = line.style;
                    spans.extend(line.spans.into_iter().map(|span| Span { style: style.patch(span.style), ..span }));
                    Line::from(spans)
                };
                lines.extend(text::diff(diff, width.saturating_sub(2)).into_iter().map(indent));
            }
            lines
        }
    }
}

fn step_name(name: &str, state: StepState) -> String {
    let Some((_, [doing, done, not_done])) = t().steps.iter().find(|(tool, _)| *tool == name) else {
        return name.into(); // from outside Kern
    };
    match state {
        StepState::Running => doing,
        StepState::Done => done,
        // "Edited" would be a lie when the edit was refused.
        StepState::Denied | StepState::Failed => not_done,
    }
    .to_string()
}

// -------------------------------------------------------------------- approval

fn question_lines(question: &Question, width: usize) -> Vec<Line<'static>> {
    let pad = |lines: Vec<Line<'static>>| -> Vec<Line<'static>> {
        lines
            .into_iter()
            .map(|mut line| {
                line.spans.insert(0, Span::raw("  "));
                line
            })
            .collect()
    };
    let inner = width.saturating_sub(4);
    match &question.request {
        Approval::Write { diff, .. } => text::diff(diff, width),
        Approval::Command { command } | Approval::Verify { command } => {
            let mut lines = pad(text::plain(command, inner, Style::new().fg(YELLOW)));
            if !question.note.is_empty() {
                lines.push(Line::default());
                let color = if question.risky { RED } else { MUTED };
                lines.extend(pad(text::plain(question.note, inner, Style::new().fg(color))));
            }
            lines
        }
        Approval::Internet { command } => {
            let mut lines = pad(text::plain(command, inner, Style::new().fg(YELLOW)));
            lines.push(Line::default());
            lines.extend(pad(text::plain(t().internet_why, inner, Style::new().fg(MUTED))));
            lines
        }
        Approval::External { source, arguments, .. } => {
            let mut lines = pad(text::plain(arguments, inner, Style::new().fg(YELLOW)));
            lines.push(Line::default());
            let warning = (t().from_outside)(source);
            lines.extend(pad(text::plain(&warning, inner, Style::new().fg(MUTED))));
            lines
        }
        Approval::Commit { message, paths, summary } => {
            let mut lines = pad(text::plain(message, inner, Style::new().fg(TEXT)));
            lines.push(Line::default());
            let details = if summary.trim().is_empty() { paths.join("\n") } else { summary.clone() };
            lines.extend(pad(text::plain(&details, inner, Style::new().fg(MUTED))));
            lines
        }
    }
}

fn ask(frame: &mut Frame, question: &mut Question, hits: &mut Vec<(Rect, Hit)>, lines: Vec<Line<'static>>, area: Rect) {
    let mut title = vec![Span::raw(" ")];
    match &question.request {
        Approval::Write { path, diff, new_file } => {
            let (added, removed) = text::diff_size(diff);
            title.push(bold(path.clone(), TEXT));
            title.extend(new_file.then(|| span(format!(" {}", t().new_label), YELLOW)));
            title.extend([span(format!(" +{added}"), GREEN), span(format!(" −{removed}"), RED)]);
        }
        Approval::Command { .. } => title.push(bold(t().run_this, TEXT)),
        Approval::Internet { .. } => title.push(bold(t().ask_internet, TEXT)),
        Approval::Verify { .. } => title.push(bold(t().run_tests, TEXT)),
        Approval::External { tool, .. } => title.push(bold((t().use_tool)(tool), TEXT)),
        Approval::Commit { .. } => title.push(bold(t().commit_this, TEXT)),
    }
    title.extend(question.score.map(|score| span(format!("  {}", (t().score)(score.into())), YELLOW)));
    title.push(Span::raw(" "));

    let room = area.height.saturating_sub(4) as usize;
    let hidden = lines.len().saturating_sub(room);
    question.hidden = hidden;
    question.scroll = question.scroll.min(hidden);
    let mut block = Box::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(if question.risky { RED } else { ACCENT }))
        .title(Line::from(title));
    if hidden > 0 {
        let last = question.scroll + room;
        block = block.title(Line::from(span(format!(" ↑↓ {} ", (t().of)(last, lines.len())), MUTED)).right_aligned());
    }
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let body = Rect { height: room as u16, ..inner };
    frame.render_widget(Paragraph::new(lines.into_iter().skip(question.scroll).take(room).collect::<Vec<_>>()), body);
    let last = row(inner, inner.height.saturating_sub(1), 1);
    let (line, places) = keys(question, inner.width as usize);
    frame.render_widget(line, last);
    for (at, width, choice) in places {
        hits.push((Rect::new(last.x + at, last.y, width, 1).intersection(last), Hit::Answer(choice)));
    }
}

/// The answers, and where each one is in the line.
fn keys(question: &Question, width: usize) -> (Line<'static>, Vec<(u16, u16, Choice)>) {
    let texts = t();
    if question.explaining {
        return (Line::from(span(format!("  {}", texts.explaining), MUTED)), Vec::new());
    }
    let (yes, always) = match question.request {
        Approval::Write { .. } => (texts.apply, Some(texts.apply_all)),
        Approval::Command { .. } | Approval::Verify { .. } | Approval::Internet { .. } => {
            (texts.run, Some(texts.always_here))
        }
        Approval::External { .. } => (texts.use_it, Some(texts.always_tool)),
        Approval::Commit { .. } => (texts.commit, None),
    };
    let build = |always: Option<&'static str>, gap: &'static str, explain: bool| {
        let mut spans = vec![Span::raw("  ")];
        let mut places = Vec::new();
        let mut at = 2;
        let mut key = |name: String, label: &str, choice: Choice| {
            let (front, back) = if choice == Choice::Yes { (BG, ACCENT) } else { (TEXT, RAISED) };
            let key = Span::styled(format!(" {name} "), Style::new().fg(front).bg(back).add_modifier(Modifier::BOLD));
            let label = span(format!(" {label}"), TEXT);
            let size = (key.width() + label.width()) as u16;
            places.push((at, size, choice));
            at += size + gap.len() as u16;
            spans.extend([key, label, Span::raw(gap)]);
        };
        key(texts.yes_key.into(), yes, Choice::Yes);
        if let Some(always) = always {
            key(texts.always_key.into(), always, Choice::Always);
        }
        key(texts.no_key.into(), texts.refuse, Choice::No);
        if explain {
            key("Tab".into(), texts.change, Choice::Explain);
        }
        (Line::from(spans), places)
    };
    let explain = question.explainable();
    let full = build(always.map(|(long, _)| long), "    ", explain);
    let short = build(always.map(|(_, short)| short), " ", explain);
    // The spaces after the last answer may be cut.
    if full.0.width() <= width + 4 {
        full
    } else if short.0.width() <= width + 1 {
        short
    } else {
        // The message box still says what Tab does.
        build(always.map(|(_, short)| short), " ", false)
    }
}

// -------------------------------------------------------------------- message box

fn composer(frame: &mut Frame, app: &mut App, area: Rect, rows: &[String], cursor: (usize, usize), shown: usize) {
    let area = column(area);
    let mut y = 0;
    if let Some(coming) = &app.coming {
        let line = row(area, 0, 1);
        frame.render_widget(Line::from(span(format!("  {coming}"), ACCENT)), line);
        app.hits.push((line, Hit::Coming));
        y += 1;
    }
    if let Some(queued) = &app.queued {
        let text = format!("  {}", (t().after_this)(&queued.replace('\n', " ")));
        frame.render_widget(Line::from(span(text, MUTED)), row(area, y, 1));
        y += 1;
    }
    let input = row(area, y, shown as u16 + 2);
    let waiting = app.question.as_ref().is_some_and(|question| !question.explaining);
    let block = Box::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(LINE))
        .padding(Padding::horizontal(1));
    let inner = block.inner(input);
    frame.render_widget(Clear, input);
    frame.render_widget(block.style(Style::new().bg(BG)), input);
    let first = (cursor.0 + 1).saturating_sub(shown);
    if app.editor.is_empty() {
        let hint = match &app.question {
            Some(question) if question.explaining => t().what_should_change,
            Some(question) if question.explainable() => t().tab_to_explain,
            Some(_) => "",
            None if app.busy() => t().write_next,
            None if app.at_home() => t().what_to_do,
            None => t().go_on,
        };
        frame.render_widget(Line::from(vec![bold("› ", ACCENT), span(hint, MUTED)]), inner);
    } else {
        let line = |(i, text): (usize, &String)| {
            let mark = if first + i == 0 { bold("› ", ACCENT) } else { Span::raw("  ") };
            Line::from(vec![mark, span(text.clone(), TEXT)])
        };
        let lines: Vec<Line> = rows.iter().skip(first).take(shown).enumerate().map(line).collect();
        frame.render_widget(Paragraph::new(lines), inner);
    }
    let writing = Rect { x: inner.x + 2, width: inner.width.saturating_sub(2), ..inner };
    app.hits.push((writing, Hit::Editor { first }));
    if !waiting && app.picker.is_none() {
        frame.set_cursor_position((inner.x + 2 + cursor.1 as u16, inner.y + (cursor.0 - first) as u16));
    }

    let status = row(area, y + shown as u16 + 2, 1);
    let status = Rect { x: status.x + 2, width: status.width.saturating_sub(4), ..status };
    let left = match app.notice() {
        Some(notice) => Line::from(span(notice.to_string(), YELLOW)),
        None if app.planning => Line::from(vec![span("● ", YELLOW), span(t().only_plans, MUTED)]),
        None => {
            let (color, text) = match app.level() {
                Level::Ask => (GREEN, t().asks_first),
                Level::Edit => (ACCENT, t().edits_freely),
                Level::Score => (ACCENT, t().scores_commands),
            };
            Line::from(vec![span("● ", color), span(text, MUTED)])
        }
    };
    let right = match app.context {
        Some((used, window)) if !app.at_home() => {
            let share = used * 100 / window.max(1);
            span((t().context)(share), if share >= 70 { RED } else { MUTED })
        }
        _ => span(t().see_commands, MUTED),
    };
    let size = (right.width() as u16).min(status.width);
    app.hits.push((Rect { x: status.right() - size, width: size, ..status }, Hit::Commands));
    two_sides(frame, status, left, Line::from(vec![Span::raw("  "), right]));
}

// -------------------------------------------------------------------- search window

fn search(frame: &mut Frame, picker: &Picker, hits: &mut Vec<(Rect, Hit)>) {
    let area = frame.area();
    // Darkens everything behind, so the window comes forward.
    for cell in &mut frame.buffer_mut().content {
        if cell.symbol() == "▀" {
            cell.set_char(' '); // half a cell of light would become a stripe
        }
        cell.set_fg(LINE).set_bg(BG);
    }
    let found = picker.found();
    let gaps = picker.kind == Kind::Commands && picker.query.is_empty() && area.height >= 27;
    // Places of the blank lines between groups of commands.
    let gap_before = |i: usize| gaps && matches!(i, 2 | 5 | 9 | 11);
    let lines = found.len().max(1) + if gaps { 4 } else { 0 };
    let height = (lines as u16 + 6).min(area.height - 2).min(25);
    let width = 76.min(area.width - 4);
    let popup = Rect::new((area.width - width) / 2, (area.height - height) / 2, width, height);
    let mut block = Box::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(LINE))
        .style(Style::new().bg(PANEL))
        .padding(Padding::new(2, 2, 1, 1));
    let room = height.saturating_sub(6) as usize;
    if found.len() > room {
        block = block.title_bottom(
            Line::from(span(format!(" {} ", (t().of)(picker.selected + 1, found.len())), MUTED)).right_aligned(),
        );
    }
    let inner = block.inner(popup);
    hits.push((area, Hit::ClosePicker));
    hits.push((popup, Hit::Nothing));
    frame.render_widget(Clear, popup);
    frame.render_widget(block, popup);

    // A long text shows only the part where the cursor is.
    let writing = Rect { x: inner.x + 2, width: inner.width.saturating_sub(2), height: 1, ..inner };
    let (rows, (place, column)) = picker.query.rows(writing.width.into());
    let query = if picker.query.is_empty() { span(picker.title(), MUTED) } else { span(rows[place].clone(), TEXT) };
    hits.push((writing, Hit::Query { row: place }));
    frame.render_widget(Line::from(vec![bold("› ", ACCENT), query]), row(inner, 0, 1));
    frame.set_cursor_position((writing.x + column as u16, writing.y));

    let list = Rect { y: inner.y + 2, height: inner.height.saturating_sub(2), ..inner };
    if found.is_empty() {
        frame.render_widget(Line::from(span(format!(" {}", t().nothing_found), MUTED)), list);
    }
    let first = if gaps { 0 } else { (picker.selected + 1).saturating_sub(room) };
    let mut y = 0;
    for (i, item) in found.iter().enumerate().skip(first) {
        y += u16::from(gap_before(i));
        if y >= list.height {
            break;
        }
        let place = row(list, y, 1);
        hits.push((place, Hit::Pick(i)));
        let chosen = i == picker.selected;
        if chosen {
            frame.render_widget(Box::new().style(Style::new().bg(RAISED)), place);
        }
        let name = if chosen { bold(format!(" {}", item.label), TEXT) } else { span(format!(" {}", item.label), TEXT) };
        // Command details carry a shortcut that a narrow window has no room for.
        let detail = if width < 60 { item.detail.split_whitespace().last().unwrap_or_default() } else { &item.detail };
        let detail = if picker.kind == Kind::Commands { detail } else { &item.detail };
        two_sides(frame, place, Line::from(name), Line::from(span(format!(" {detail} "), MUTED)));
        y += 1;
    }
}

//! What the model did between one thing it said and the next, told in one line that opens.

use std::ops::Range;

use kern_cli::language::t;
use kern_cli::tui::app::{App, Block, Entry, StepState};
use kern_cli::tui::clock_time;

use crate::words::words;

/// What kind of thing a step does, for whoever does not know the tools.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doing {
    Think,
    Look,
    Write,
    Test,
    Run,
    Save,
    Outside,
}

pub fn kind(tool: &str) -> Doing {
    match tool {
        "list_files" | "search_files" | "read_file" | "git" => Doing::Look,
        "write_file" | "edit_file" => Doing::Write,
        "verify" | "build" => Doing::Test,
        "git_commit" => Doing::Save,
        "load_extra" | "use_extra" => Doing::Outside,
        _ => Doing::Run,
    }
}

fn is_work(entry: &Entry) -> bool {
    matches!(entry.block, Block::Step { .. } | Block::Thought { .. })
}

/// The steps that come together. The one that waits for the person is left out, because the question tells it.
pub fn groups(entries: &[Entry], asking: bool) -> Vec<Range<usize>> {
    let waits = |entry: &Entry| asking && matches!(entry.block, Block::Step { state: StepState::Running, .. });
    let mut groups: Vec<Range<usize>> = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        if !is_work(entry) || waits(entry) {
            continue;
        }
        match groups.last_mut() {
            Some(last) if last.end == index => last.end += 1,
            _ => groups.push(index..index + 1),
        }
    }
    groups
}

/// What the model is doing now, or `Think` between two steps.
pub fn now(app: &App) -> Doing {
    match app.entries.last().map(|entry| &entry.block) {
        Some(Block::Step { name, state: StepState::Running | StepState::Drafting, .. }) => kind(name),
        _ => Doing::Think,
    }
}

/// What the latest of these steps does, even when it ended.
pub fn latest(entries: &[Entry]) -> Doing {
    let step = entries.iter().rev().find_map(|entry| match &entry.block {
        Block::Step { name, .. } => Some(kind(name)),
        _ => None,
    });
    step.unwrap_or(Doing::Think)
}

/// Whether this diff made the file.
pub fn creates(diff: &str) -> bool {
    diff.lines().nth(2).is_some_and(|line| line.starts_with("@@ -0,0"))
}

/// The files that these entries created and changed.
pub fn files(entries: &[Entry]) -> (Vec<&str>, Vec<&str>) {
    let (mut created, mut changed): (Vec<&str>, Vec<&str>) = Default::default();
    for entry in entries {
        let Block::Step { target, diff: Some(diff), .. } = &entry.block else { continue };
        if created.contains(&target.as_str()) || changed.contains(&target.as_str()) {
            continue;
        }
        if creates(diff) { created.push(target) } else { changed.push(target) }
    }
    (created, changed)
}

/// How the last test of these entries went, or `None` when nothing was tested after the last change.
pub fn tested(entries: &[Entry]) -> Option<bool> {
    entries.iter().rev().find_map(|entry| match &entry.block {
        Block::Step { diff: Some(_), .. } => Some(None),
        Block::Step { name, state, .. } if kind(name) == Doing::Test => match state {
            StepState::Done => Some(Some(true)),
            StepState::Failed => Some(Some(false)),
            _ => None,
        },
        _ => None,
    })?
}

/// Joins the parts as a person would, with a capital letter.
pub fn sentence(parts: &[String]) -> String {
    let text = match parts {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{}{}{last}", first.join(", "), words().work.and),
    };
    let mut letters = text.chars();
    letters.next().map_or(String::new(), |first| first.to_uppercase().chain(letters).collect())
}

/// What was done, in the order in which it happened.
pub fn told(entries: &[Entry]) -> String {
    let said = &words().work;
    let mut order: Vec<Doing> = Vec::new();
    let (mut looked, mut ran, mut denied, mut failed): (Vec<&str>, usize, usize, usize) = Default::default();
    let mut test = None;
    for entry in entries {
        let Block::Step { name, target, state, .. } = &entry.block else { continue };
        let kind = kind(name);
        match (kind, state) {
            (Doing::Test, StepState::Done | StepState::Failed) => test = Some(*state == StepState::Done),
            (_, StepState::Denied) => {
                denied += 1;
                continue;
            }
            (_, StepState::Failed) => {
                failed += 1;
                continue;
            }
            (Doing::Look, _) if name == "read_file" && !looked.contains(&target.as_str()) => looked.push(target),
            (Doing::Run, _) => ran += 1,
            _ => {}
        }
        if !order.contains(&kind) {
            order.push(kind);
        }
    }
    let (created, changed) = files(entries);
    let mut parts = Vec::new();
    for kind in order {
        match kind {
            Doing::Look => parts.push((said.looked)(looked.len())),
            Doing::Write => {
                parts.extend((!created.is_empty()).then(|| (said.created)(created.len())));
                parts.extend((!changed.is_empty()).then(|| (said.changed)(changed.len())));
            }
            Doing::Test => parts.push(if test == Some(false) { said.failed_test } else { said.tested }.into()),
            Doing::Run => parts.push((said.ran)(ran)),
            Doing::Save => parts.push(said.saved.into()),
            Doing::Outside => parts.push(said.outside.into()),
            Doing::Think => {}
        }
    }
    parts.extend((failed > 0).then(|| (said.failed)(failed)));
    parts.extend((denied > 0).then(|| (said.denied)(denied)));
    if parts.is_empty() {
        let took = entries.iter().filter_map(|entry| match &entry.block {
            Block::Thought { took, .. } => *took,
            _ => None,
        });
        return (t().thought_for)(&clock_time(took.sum()));
    }
    sentence(&parts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kern_cli::language::Language;

    fn step(name: &str, target: &str, state: StepState, diff: Option<&str>) -> Entry {
        let (summary, diff) = (String::new(), diff.map(String::from));
        let block = Block::Step { name: name.into(), target: target.into(), state, summary, diff, draft: None };
        Entry { block, lines: None, open: false }
    }

    const NEW: &str = "--- a\n+++ a\n@@ -0,0 +1 @@\n+um\n";
    const OLD: &str = "--- a\n+++ a\n@@ -1 +1 @@\n-um\n+dois\n";

    #[test]
    fn the_work_is_told_in_one_line() {
        Language::Portuguese.set();
        let done = StepState::Done;
        let list = [
            step("read_file", "a", done, None),
            step("read_file", "a", done, None),
            step("read_file", "b", done, None),
            step("write_file", "c", done, Some(NEW)),
            step("edit_file", "c", done, Some(OLD)),
            step("edit_file", "a", done, Some(OLD)),
            step("verify", "", done, None),
        ];
        assert_eq!(told(&list), "Olhou 2 arquivos, criou 1 arquivo, mudou 1 arquivo e testou");
        assert_eq!(told(&[step("edit_file", "a", StepState::Denied, None)]), "1 passo recusado");
        assert_eq!(told(&[step("verify", "", StepState::Failed, None)]), "Os testes falharam");
    }

    #[test]
    fn a_test_from_before_the_change_does_not_count() {
        let (test, change) =
            (step("verify", "", StepState::Done, None), step("edit_file", "a", StepState::Done, Some(OLD)));
        assert_eq!(tested(&[test, change]), None);
        let (test, change) =
            (step("verify", "", StepState::Done, None), step("edit_file", "a", StepState::Done, Some(OLD)));
        assert_eq!(tested(&[change, test]), Some(true));
    }

    #[test]
    fn what_the_question_tells_is_left_out() {
        let say = || Entry { block: Block::Answer("oi".into()), lines: None, open: true };
        let done = || step("read_file", "a", StepState::Done, None);
        let waits = step("edit_file", "a", StepState::Running, None);
        let list = [say(), done(), done(), say(), done(), waits];
        assert_eq!(groups(&list, true), [1..3, 4..5]);
        assert_eq!(groups(&list, false), [1..3, 4..6]);
    }
}

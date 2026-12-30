//! Makes the conversation fit the model's window. The current request is never cut, and a tool call
//! never loses its result, because chat templates break without the pair.

use kern_llm::{Message, Role};
use serde_json::Value;

use crate::history::Exchange;

const SHORT_RESULT: usize = 240;
/// Ends a text that was cut out of a call. A model that copies it must not write it to a file.
pub const CUT_TEXT: &str = " characters in total]";

/// Shortening goes down to this share of the budget. Whatever it changes has to be read again from there on, which takes
/// a minute without a graphics card, so it must not happen at every step.
const COMPACT_TO: f64 = 0.6;
/// The tool that brings the instructions of a skill.
const LOAD: &str = "load_extra";
/// The tool that writes the task list, which has a note of its own.
const TASKS: &str = "update_tasks";
/// Steps that stay even above `COMPACT_TO`, because the model is still working with them.
const RECENT_STEPS: usize = 3;

pub struct Fitted {
    pub messages: Vec<Message>,
    pub tokens: usize,
    /// Size before shortening, when something had to go.
    pub before: Option<usize>,
}

/// What already left the conversation. It is kept between steps, so the prompt only grows until the next shortening.
#[derive(Default)]
pub struct Removed {
    /// Finished questions, counted from the first.
    turns: usize,
    /// Steps of the current request.
    steps: Vec<String>,
    /// The task list of the model, as it was in the latest shortening.
    tasks: String,
}

impl Removed {
    /// A new request starts without steps, but the old questions stay out.
    pub fn next_request(&mut self) {
        self.steps.clear();
        self.tasks.clear();
    }
}

/// `history` holds finished requests; `current` starts with the request being worked on.
/// Results shortened here stay short, so `current` changes in place.
/// Returns `None` when even the smallest version does not fit.
pub fn fit(
    system: &str,
    history: &[Exchange],
    current: &mut Vec<Message>,
    removed: &mut Removed,
    tasks: &str,
    budget: usize,
    count: &dyn Fn(&[Message]) -> usize,
) -> Option<Fitted> {
    removed.turns = removed.turns.min(history.len());
    let mut messages = build(system, history, current, removed);
    let first = count(&messages);
    let mut tokens = first;
    if tokens > budget {
        removed.tasks = tasks.into();
        let enough = (budget as f64 * COMPACT_TO) as usize;
        let latest = last_steps(current, 1);
        forget_thoughts(&mut current[..latest]);
        messages = build(system, history, current, removed);
        tokens = count(&messages);
        while tokens > enough && shorten_oldest_result(current, RECENT_STEPS) {
            messages = build(system, history, current, removed);
            tokens = count(&messages);
        }
        while tokens > enough {
            let steps = current.iter().filter(|m| !m.tool_calls.is_empty()).count();
            if removed.turns < history.len() {
                removed.turns += 1;
            } else if !(steps > RECENT_STEPS && remove_oldest_step(current, &mut removed.steps)) {
                if tokens <= budget {
                    break;
                }
                if !(shorten_oldest_result(current, 1)
                    || forget_thoughts(current)
                    || halve_largest_result(current)
                    || remove_oldest_step(current, &mut removed.steps)
                    || shorten_arguments(current))
                {
                    return None;
                }
            }
            messages = build(system, history, current, removed);
            tokens = count(&messages);
        }
    }
    Some(Fitted { messages, tokens, before: (tokens < first).then_some(first) })
}

/// The notes about what was removed go with the first message after it. In the system prompt they would make the server
/// read the instructions and the tools again.
fn build(system: &str, history: &[Exchange], current: &[Message], removed: &Removed) -> Vec<Message> {
    let mut messages = vec![Message::system(system)];
    // The model copies the answers it sees, so a false one stays out and its question joins the next message.
    let mut undone = String::new();
    for (number, exchange) in history.iter().enumerate().skip(removed.turns) {
        if exchange.is_false() {
            undone += &format!("[Asked before, and still not done: {}]\n\n", exchange.question);
            continue;
        }
        let next = messages.len();
        messages.extend(exchange.messages(number));
        messages[next].content.insert_str(0, &std::mem::take(&mut undone));
    }
    let request = messages.len();
    messages.extend_from_slice(current);
    messages[request].content.insert_str(0, &undone);
    if !removed.steps.is_empty() {
        messages[request].content += &format!("\n\n[Steps you already took for this: {}]", removed.steps.join("; "));
    }
    if !removed.tasks.is_empty() {
        messages[request].content += &format!("\n\n[Your task list:\n{}]", removed.tasks);
    }
    if removed.turns > 0 {
        let mut note = String::from("[Earlier in this conversation, shortened:");
        for exchange in &history[removed.turns.saturating_sub(5)..removed.turns] {
            let Exchange { question, answer, .. } = exchange;
            let answer = if exchange.is_false() { "nothing was done" } else { answer };
            note += &format!("\n- asked: {} | answered: {}", one_line(question, 100), one_line(answer, 100));
        }
        messages[1].content.insert_str(0, &(note + "]\n\n"));
    }
    messages
}

/// Replaces long tool results with one line, except those of the latest step, which the model still needs.
pub fn shorten_old_results(current: &mut [Message]) -> bool {
    let latest = last_steps(current, 1);
    let mut changed = forget_thoughts(&mut current[..latest]);
    for message in current[..latest].iter_mut().filter(|m| m.role == Role::Tool) {
        if let Some(short) = short_result(&message.content) {
            message.content = short;
            changed = true;
        }
    }
    changed
}

/// Where the last `count` steps of the request start.
fn last_steps(current: &[Message], count: usize) -> usize {
    let steps = current.iter().enumerate().filter(|(_, m)| !m.tool_calls.is_empty());
    steps.map(|(at, _)| at).rev().take(count).last().unwrap_or(0)
}

/// The same for a single result: first one that the model asked for again later, then the oldest.
/// The last `recent` steps stay whole.
fn shorten_oldest_result(current: &mut [Message], recent: usize) -> bool {
    let end = last_steps(current, recent);
    let calls: Vec<_> = current.iter().flat_map(|m| &m.tool_calls).map(|c| (&c.id, &c.function)).collect();
    let asked_again = |id: Option<&str>| {
        let place = calls.iter().position(|(call, _)| Some(call.as_str()) == id);
        place.is_some_and(|at| calls[at + 1..].iter().any(|(_, function)| *function == calls[at].1))
    };
    // Instructions are for the whole request, so they only go when there is no other way.
    let kept =
        |id: Option<&str>| recent > 1 && calls.iter().any(|(call, f)| Some(call.as_str()) == id && f.name == LOAD);
    let long = |m: &&(usize, &Message)| {
        let (_, m) = m;
        m.role == Role::Tool && short_result(&m.content).is_some() && !kept(m.tool_call_id.as_deref())
    };
    let results: Vec<_> = current[..end].iter().enumerate().collect();
    let mut old = results.iter().filter(long);
    let again = old.clone().find(|(_, m)| asked_again(m.tool_call_id.as_deref()));
    let Some(&(at, _)) = again.or_else(|| old.next()) else { return false };
    current[at].content = short_result(&current[at].content).unwrap_or_default();
    true
}

fn forget_thoughts(messages: &mut [Message]) -> bool {
    let mut changed = false;
    for message in messages.iter_mut().filter(|message| !message.reasoning_content.is_empty()) {
        message.reasoning_content.clear();
        changed = true;
    }
    changed
}

/// One line in the place of a long result, or `None` when it is already short.
pub fn short_result(text: &str) -> Option<String> {
    (text.len() > SHORT_RESULT).then(|| {
        format!(
            "[old result removed: {} lines, starting with: {}. Call the tool again if you need it]",
            text.lines().count(),
            one_line(text, 80)
        )
    })
}

fn halve_largest_result(current: &mut [Message]) -> bool {
    const MARK: &str = "\n[... middle removed to fit ...]\n";
    let Some(message) = current.iter_mut().filter(|m| m.role == Role::Tool).max_by_key(|m| m.content.len()) else {
        return false;
    };
    if message.content.len() < 2 * SHORT_RESULT {
        return false;
    }
    let content: Vec<char> = message.content.replace(MARK, "\n").chars().collect();
    let part = content.len() / 4;
    let (head, tail) = (&content[..part], &content[content.len() - part..]);
    message.content = head.iter().collect::<String>() + MARK + &tail.iter().collect::<String>();
    true
}

/// Drops the oldest call with its results, keeping a note of what it was.
fn remove_oldest_step(current: &mut Vec<Message>, removed: &mut Vec<String>) -> bool {
    let steps: Vec<usize> = (0..current.len()).filter(|&i| !current[i].tool_calls.is_empty()).collect();
    let loads = |&&step: &&usize| current[step].tool_calls.iter().any(|call| call.function.name == LOAD);
    let older = &steps[..steps.len().saturating_sub(1)];
    let Some(&oldest) = older.iter().find(|step| !loads(step)).or(older.first()) else { return false };
    let next = steps[steps.iter().position(|&step| step == oldest).unwrap_or(0) + 1];
    let end = (oldest + 1..next).find(|&i| current[i].role != Role::Tool).unwrap_or(next);
    let step: Vec<Message> = current.drain(oldest..end).collect();
    for call in step.iter().flat_map(|m| &m.tool_calls).filter(|call| call.function.name != TASKS) {
        let result = step.iter().find(|m| m.tool_call_id.as_deref() == Some(&call.id));
        let result = result.map_or("", |m| m.content.as_str());
        let code = |text: &str| {
            text.split("exit code ").nth(1).and_then(|rest| rest.split_whitespace().next()).map(String::from)
        };
        let ending = match call.function.name.as_str() {
            _ if result.starts_with("Error:") => " (failed)".into(),
            "run_command" => {
                code(result).filter(|code| code != "0").map_or(String::new(), |code| format!(" (exit code {code})"))
            }
            _ => String::new(),
        };
        removed.push(format!("{} {}{ending}", call.function.name, subject(&call.function.arguments)));
    }
    let excess = removed.len().saturating_sub(12);
    removed.drain(..excess);
    true
}

/// What a call was about, without the texts that it carried.
fn subject(arguments: &str) -> String {
    let arguments: Value = serde_json::from_str(arguments).unwrap_or_default();
    let main = ["path", "command", "pattern", "name", "action"].iter().find_map(|key| arguments[*key].as_str());
    let main = one_line(main.map_or_else(|| arguments.to_string(), str::to_string).as_str(), 60);
    // Without what it tried, the model tries the same edit again.
    match (arguments["old_text"].as_str(), arguments["new_text"].as_str()) {
        (Some(old), Some(new)) => {
            let (old, new) = different(old, new);
            format!("{main}: `{}` to `{}`", one_line(old, 60), one_line(new, 60))
        }
        _ => main,
    }
}

/// What an edit really changes, from the first different line to the last.
fn different<'a>(old: &'a str, new: &'a str) -> (&'a str, &'a str) {
    let same = |a: &mut dyn Iterator<Item = &'a str>, b: &mut dyn Iterator<Item = &'a str>| {
        a.zip(b).take_while(|(a, b)| a == b).map(|(a, _)| a.len()).sum::<usize>()
    };
    let start = same(&mut old.split_inclusive('\n'), &mut new.split_inclusive('\n'));
    let (old, new) = (&old[start..], &new[start..]);
    let end = same(&mut old.split_inclusive('\n').rev(), &mut new.split_inclusive('\n').rev());
    (&old[..old.len() - end], &new[..new.len() - end])
}

/// Last resort: the file the model just wrote is already on disk, so its text can leave the conversation.
fn shorten_arguments(current: &mut [Message]) -> bool {
    let mut changed = false;
    for call in current.iter_mut().flat_map(|m| &mut m.tool_calls) {
        if let Some(short) = short_arguments(&call.function.arguments) {
            call.function.arguments = short;
            changed = true;
        }
    }
    changed
}

/// The same call without its long texts, or `None` when it has none.
pub fn short_arguments(json: &str) -> Option<String> {
    let Ok(Value::Object(mut arguments)) = serde_json::from_str(json) else { return None };
    let mut changed = false;
    for value in arguments.values_mut() {
        if let Value::String(text) = value
            && text.len() > SHORT_RESULT
        {
            *text = format!("{} [{}{CUT_TEXT}", one_line(text, 80), text.chars().count());
            changed = true;
        }
    }
    changed.then(|| Value::Object(arguments).to_string())
}

pub fn one_line(text: &str, limit: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= limit { line } else { line.chars().take(limit - 1).collect::<String>() + "…" }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kern_llm::ToolCall;

    fn count(messages: &[Message]) -> usize {
        messages
            .iter()
            .map(|m| {
                m.content.len()
                    + m.reasoning_content.len()
                    + m.tool_calls.iter().map(|c| c.function.arguments.len()).sum::<usize>()
            })
            .sum()
    }

    fn step(id: usize, argument: usize, result: usize) -> [Message; 2] {
        let call = ToolCall::parse(id.to_string(), "read_file", &format!("{{\"path\":\"{}\"}}", "p".repeat(argument)));
        [Message::assistant("", std::slice::from_ref(&call)), Message::tool(&call, "r".repeat(result))]
    }

    /// Every tool result must follow a message that asked for it.
    fn assert_paired(messages: &[Message]) {
        let mut open: Vec<&str> = Vec::new();
        for message in messages {
            match message.role {
                Role::Tool => {
                    let id = message.tool_call_id.as_deref().unwrap();
                    assert!(open.contains(&id), "result {id} without its call");
                    open.retain(|&o| o != id);
                }
                _ => {
                    assert!(open.is_empty(), "calls without result: {open:?}");
                    open = message.tool_calls.iter().map(|c| c.id.as_str()).collect();
                }
            }
        }
    }

    #[test]
    fn a_small_prompt_is_left_alone() {
        let mut current = vec![Message::user("oi")];
        let fitted =
            fit("sys", &[Exchange::new("a", "b")], &mut current, &mut Removed::default(), "", 100, &count).unwrap();
        assert_eq!((fitted.messages.len(), fitted.before), (4, None));
    }

    #[test]
    fn old_turns_go_first_and_leave_a_note() {
        let history: Vec<_> = (0..8).map(|n| Exchange::new(format!("pergunta {n}"), "x".repeat(300))).collect();
        let mut current = vec![Message::user("pedido atual")];
        let fitted = fit("sys", &history, &mut current, &mut Removed::default(), "", 1500, &count).unwrap();
        assert!(fitted.tokens <= 1500 && fitted.before.is_some());
        assert!(fitted.messages[1].content.contains("asked: pergunta"));
        assert!(fitted.messages.last().unwrap().content.ends_with("pedido atual"));
    }

    #[test]
    fn long_work_fits_without_losing_the_request_or_breaking_pairs() {
        for budget in [1500, 3000, 9000] {
            let mut current = vec![Message::user("pedido atual")];
            for id in 0..6 {
                current.extend(step(id, 200, 3000));
            }
            // A failed verification adds a user message in the middle of the work.
            current.push(Message::assistant("pronto", &[]));
            current.push(Message::user("os testes falharam"));
            current.extend(step(9, 200, 3000));
            let fitted = fit("sys", &[], &mut current, &mut Removed::default(), "", budget, &count).unwrap();
            assert!(fitted.tokens <= budget, "{budget}");
            assert!(fitted.messages.iter().any(|m| m.content.starts_with("pedido atual")));
            assert_paired(&fitted.messages);
        }
    }

    /// How much of the prompt the server has to read again, over a long piece of work.
    #[test]
    fn a_full_window_is_not_read_again_at_every_step() {
        let history: Vec<_> = (0..4).map(|n| Exchange::new(format!("pergunta {n}"), "x".repeat(300))).collect();
        let (mut current, mut removed) = (vec![Message::user("pedido atual")], Removed::default());
        let mut before: Vec<Message> = Vec::new();
        let (mut rereads, mut steps) = (0, 0);
        for id in 0..60 {
            current.extend(step(id, 200, 200));
            let fitted = fit("sys", &history, &mut current, &mut removed, "", 9000, &count).unwrap();
            assert!(fitted.tokens <= 9000);
            assert_eq!(fitted.messages[0].content, "sys");
            assert_paired(&fitted.messages);
            let same = before.iter().zip(&fitted.messages).take_while(|(a, b)| a.content == b.content).count();
            rereads += usize::from(same < before.len());
            steps += 1;
            before = fitted.messages;
        }
        assert!(before[1].content.contains("Steps you already took"));
        assert!(rereads * 6 < steps, "{rereads} of {steps}");
    }

    #[test]
    fn what_was_read_stays_until_the_window_is_full() {
        let mut current = vec![Message::user("pedido atual")];
        let mut removed = Removed::default();
        let mut shortened = 0;
        for id in 0..30 {
            current.extend(step(id, id, 1000));
            let fitted = fit("sys", &[], &mut current, &mut removed, "", 9000, &count).unwrap();
            shortened += usize::from(fitted.before.is_some());
            let whole = current.iter().filter(|m| m.content.len() == 1000).count();
            assert!(whole >= 3.min(id + 1), "{whole} at {id}");
        }
        assert!(shortened <= 8, "{shortened}");
    }

    #[test]
    fn a_result_that_was_asked_for_again_goes_first() {
        let mut current = vec![Message::user("pedido atual")];
        for (id, argument, result) in [(0, 1, 250), (1, 2, 4000), (2, 3, 250), (3, 2, 4000), (4, 4, 250), (5, 5, 250)] {
            current.extend(step(id, argument, result));
        }
        fit("sys", &[], &mut current, &mut Removed::default(), "", 8800, &count).unwrap();
        let whole: Vec<bool> = current.iter().skip(2).step_by(2).map(|m| !m.content.starts_with('[')).collect();
        assert_eq!(whole, [true, false, true, true, true, true]);
    }

    #[test]
    fn instructions_stay_and_removed_steps_say_what_they_were() {
        let skill = ToolCall::parse("skill", "load_extra", r#"{"name":"changelog"}"#);
        let mut current = vec![Message::user("pedido atual"), Message::assistant("", std::slice::from_ref(&skill))];
        current.push(Message::tool(&skill, "s".repeat(900)));
        let edit = ToolCall::parse("edit", "edit_file", r#"{"old_text":"a","path":"app.py"}"#);
        current.extend([Message::assistant("", std::slice::from_ref(&edit)), Message::tool(&edit, "Error: not found")]);
        let mut removed = Removed::default();
        for id in 0..30 {
            current.extend(step(id, 100, 1000));
            assert_paired(&fit("sys", &[], &mut current, &mut removed, "", 6000, &count).unwrap().messages);
        }
        assert!(current.iter().any(|m| m.content == "s".repeat(900)));
        let mut current = vec![Message::user("x"), Message::assistant("", std::slice::from_ref(&edit))];
        current.push(Message::tool(&edit, "Error: not found"));
        current.extend(step(1, 1, 1));
        let mut notes = Vec::new();
        assert!(remove_oldest_step(&mut current, &mut notes));
        assert_eq!(notes, ["edit_file app.py (failed)"]);
        let edit = r#"{"old_text":"def f():\n    return 1\n","new_text":"def f():\n    return 2\n","path":"app.py"}"#;
        assert_eq!(subject(edit), "app.py: `return 1` to `return 2`");
        assert_eq!(subject(r#"{"old_text":"a","new_text":"a\nb","path":"app.py"}"#), "app.py: `a` to `a b`");
    }

    #[test]
    fn old_thoughts_leave_before_the_results_that_matter() {
        let mut current = vec![Message::user("pedido atual")];
        for id in 0..2 {
            let [call, result] = step(id, 10, 200);
            current.extend([call.thought("t".repeat(600)), result]);
        }
        let fitted = fit("sys", &[], &mut current, &mut Removed::default(), "", 1500, &count).unwrap();
        let thoughts: Vec<usize> = fitted.messages.iter().map(|m| m.reasoning_content.len()).collect();
        assert_eq!(thoughts, [0, 0, 0, 0, 600, 0]);
        assert!(fit("sys", &[], &mut current, &mut Removed::default(), "", 700, &count).is_some());
    }

    #[test]
    fn a_request_larger_than_the_window_is_refused() {
        assert!(
            fit("sys", &[], &mut vec![Message::user("x".repeat(500))], &mut Removed::default(), "", 100, &count)
                .is_none()
        );
    }
}

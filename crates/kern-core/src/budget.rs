//! Makes the conversation fit the model's window. The current request is never cut, and a tool call
//! never loses its result, because chat templates break without the pair.

use kern_llm::{Message, Role};
use serde_json::Value;

/// Share of the budget that triggers shortening, before the prompt really overflows.
const COMPACT_AT: f64 = 0.7;
const SHORT_RESULT: usize = 240;

pub struct Fitted {
    pub messages: Vec<Message>,
    pub tokens: usize,
    /// Size before shortening, when something had to go.
    pub before: Option<usize>,
}

/// `history` holds finished question and answer pairs; `current` starts with the request being worked on.
/// Results shortened here stay short, so `current` changes in place.
/// Returns `None` when even the smallest version does not fit.
pub fn fit(
    system: &str,
    history: &[(String, String)],
    current: &mut Vec<Message>,
    budget: usize,
    count: &dyn Fn(&[Message]) -> usize,
) -> Option<Fitted> {
    let mut kept = 0; // first history pair still included
    let mut removed_steps: Vec<String> = Vec::new();
    let build = |kept: usize, removed: &[String], current: &[Message]| {
        let mut prompt = system.to_string();
        if kept > 0 {
            prompt += "\n\nEarlier in this conversation (shortened):";
            for (question, answer) in &history[kept.saturating_sub(5)..kept] {
                prompt += &format!("\n- asked: {} | answered: {}", one_line(question, 100), one_line(answer, 100));
            }
        }
        if !removed.is_empty() {
            prompt += &format!("\n\nSteps you already took for this request: {}", removed.join("; "));
        }
        let mut messages = vec![Message::system(prompt)];
        for (question, answer) in &history[kept..] {
            messages.push(Message::user(question.clone()));
            messages.push(Message::assistant(answer.clone(), &[]));
        }
        messages.extend_from_slice(current);
        messages
    };

    let mut messages = build(kept, &removed_steps, current);
    let first = count(&messages);
    let mut tokens = first;
    if tokens as f64 > budget as f64 * COMPACT_AT && shorten_old_results(current) {
        messages = build(kept, &removed_steps, current);
        tokens = count(&messages);
    }
    while tokens > budget {
        if kept < history.len() {
            kept += 1;
        } else if !(halve_largest_result(current)
            || remove_oldest_step(current, &mut removed_steps)
            || shorten_arguments(current))
        {
            return None;
        }
        messages = build(kept, &removed_steps, current);
        tokens = count(&messages);
    }
    Some(Fitted { messages, tokens, before: (tokens < first).then_some(first) })
}

/// Replaces long tool results with one line, except those of the latest step, which the model still needs.
pub fn shorten_old_results(current: &mut [Message]) -> bool {
    let latest = current.iter().rposition(|m| !m.tool_calls.is_empty()).unwrap_or(0);
    let mut changed = false;
    for message in current[..latest].iter_mut().filter(|m| m.role == Role::Tool) {
        if message.content.len() > SHORT_RESULT {
            message.content = format!(
                "[old result removed: {} lines, starting with: {}. Call the tool again if you need it]",
                message.content.lines().count(),
                one_line(&message.content, 80)
            );
            changed = true;
        }
    }
    changed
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
    let [oldest, next, ..] = steps[..] else { return false };
    let end = (oldest + 1..next).find(|&i| current[i].role != Role::Tool).unwrap_or(next);
    for message in current.drain(oldest..end) {
        removed.extend(
            message
                .tool_calls
                .iter()
                .map(|call| format!("{} {}", call.function.name, one_line(&call.function.arguments, 60))),
        );
    }
    let excess = removed.len().saturating_sub(12);
    removed.drain(..excess);
    true
}

/// Last resort: the file the model just wrote is already on disk, so its text can leave the conversation.
fn shorten_arguments(current: &mut [Message]) -> bool {
    let mut changed = false;
    for call in current.iter_mut().flat_map(|m| &mut m.tool_calls) {
        let Ok(Value::Object(mut arguments)) = serde_json::from_str(&call.function.arguments) else { continue };
        for value in arguments.values_mut() {
            if let Value::String(text) = value
                && text.len() > 2 * SHORT_RESULT
            {
                *text = format!("{} [{} characters in total]", one_line(text, 80), text.chars().count());
                changed = true;
            }
        }
        call.function.arguments = Value::Object(arguments).to_string();
    }
    changed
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
            .map(|m| m.content.len() + m.tool_calls.iter().map(|c| c.function.arguments.len()).sum::<usize>())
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
        let fitted = fit("sys", &[("a".into(), "b".into())], &mut current, 100, &count).unwrap();
        assert_eq!((fitted.messages.len(), fitted.before), (4, None));
    }

    #[test]
    fn old_turns_go_first_and_leave_a_note() {
        let history: Vec<_> = (0..8).map(|n| (format!("pergunta {n}"), "x".repeat(300))).collect();
        let mut current = vec![Message::user("pedido atual")];
        let fitted = fit("sys", &history, &mut current, 1500, &count).unwrap();
        assert!(fitted.tokens <= 1500 && fitted.before.is_some());
        assert!(fitted.messages[0].content.contains("asked: pergunta"));
        assert_eq!(fitted.messages.last().unwrap().content, "pedido atual");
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
            let fitted = fit("sys", &[], &mut current, budget, &count).unwrap();
            assert!(fitted.tokens <= budget, "{budget}");
            assert!(fitted.messages.iter().any(|m| m.content == "pedido atual"));
            assert_paired(&fitted.messages);
        }
    }

    #[test]
    fn a_request_larger_than_the_window_is_refused() {
        assert!(fit("sys", &[], &mut vec![Message::user("x".repeat(500))], 100, &count).is_none());
    }
}

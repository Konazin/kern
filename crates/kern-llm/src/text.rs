//! Text-level fallbacks: private reasoning inside the content, tool calls written as text, size estimates.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value};

use crate::{Message, ToolCall};

const OPEN: &str = "<think>";
const CLOSE: &str = "</think>";

/// Splits `<think>` blocks from visible text, including tags cut in half between two chunks.
#[derive(Default)]
pub(crate) struct ThinkFilter {
    pending: String,
    private: bool,
}

impl ThinkFilter {
    /// Returns `(public, private)` text ready to use.
    pub fn feed(&mut self, fragment: &str) -> (String, String) {
        let mut data = std::mem::take(&mut self.pending) + fragment;
        let (mut public, mut private) = (String::new(), String::new());
        loop {
            let tag = if self.private { CLOSE } else { OPEN };
            let output = if self.private { &mut private } else { &mut public };
            if let Some(at) = data.find(tag) {
                output.push_str(&data[..at]);
                data.drain(..at + tag.len());
                self.private = !self.private;
                continue;
            }
            let held = (1..tag.len()).rev().find(|&size| data.ends_with(&tag[..size])).unwrap_or(0);
            self.pending = data.split_off(data.len() - held);
            output.push_str(&data);
            return (public, private);
        }
    }

    pub fn finish(&mut self) -> (String, String) {
        let rest = std::mem::take(&mut self.pending);
        if self.private { (String::new(), rest) } else { (rest, String::new()) }
    }
}

static BLOCK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<tool_call>\s*(.*?)\s*</tool_call>").unwrap());
static FUNCTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<function=([\w.-]+)>(.*?)</function>").unwrap());
static PARAMETER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)<parameter=([\w.-]+)>\n?(.*?)\n?</parameter>").unwrap());

/// Finds tool calls a model wrote as plain text, in both formats used by the Qwen family.
/// Returns the text without the calls, or `None` when there is nothing to run.
pub fn tool_calls_from_text(content: &str) -> Option<(String, Vec<ToolCall>)> {
    let mut calls = Vec::new();
    let rest = BLOCK.replace_all(content, |found: &regex::Captures| match parse_block(&found[1], calls.len()) {
        Some(call) => {
            calls.push(call);
            String::new()
        }
        None => found[0].to_string(),
    });
    (!calls.is_empty()).then(|| (rest.trim().to_string(), calls))
}

fn parse_block(block: &str, index: usize) -> Option<ToolCall> {
    let id = format!("text_{index}");
    if let Some(found) = FUNCTION.captures(block) {
        let arguments: Map<String, Value> =
            PARAMETER.captures_iter(&found[2]).map(|p| (p[1].to_string(), Value::String(p[2].to_string()))).collect();
        return Some(ToolCall { id, name: found[1].to_string(), arguments: Ok(Value::Object(arguments)) });
    }
    let value: Value = serde_json::from_str(block).ok()?;
    let name = value.get("name").and_then(Value::as_str)?;
    let arguments = value.get("arguments").or_else(|| value.get("parameters")).cloned().unwrap_or(Value::Null);
    let raw = match arguments {
        Value::String(text) => text,
        Value::Null => String::new(),
        other => other.to_string(),
    };
    Some(ToolCall::parse(id, name, &raw))
}

/// Rough prompt size for backends that cannot count. It counts words and symbols instead of characters,
/// which follows BPE tokenizers better on code. The weights were fitted in ZeroCoding against llama-server.
pub fn estimate_tokens(messages: &[Message], tools: &[Value]) -> usize {
    static PIECE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\w+|[^\w\s]").unwrap());
    let pieces = |text: &str| -> usize { PIECE.find_iter(text).map(|p| p.as_str().chars().count().div_ceil(6)).sum() };
    let mut total: f64 = messages
        .iter()
        .map(|message| {
            let calls = if message.tool_calls.is_empty() {
                0
            } else {
                pieces(&serde_json::to_string(&message.tool_calls).unwrap_or_default())
            };
            (pieces(&message.content) + calls) as f64 + 3.8
        })
        .sum();
    if !tools.is_empty() {
        total += 0.506 * pieces(&serde_json::to_string(tools).unwrap_or_default()) as f64 + 272.0;
    }
    total.ceil() as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasoning_is_split_even_when_tags_are_cut() {
        let mut filter = ThinkFilter::default();
        let (mut public, mut private) = (String::new(), String::new());
        for part in ["oi <th", "ink>segr", "edo</thi", "nk> é a < b", "<"] {
            let (a, b) = filter.feed(part);
            public += &a;
            private += &b;
        }
        let (a, b) = filter.finish();
        assert_eq!((public + &a, private + &b), ("oi  é a < b<".into(), "segredo".into()));
    }

    #[test]
    fn json_and_xml_calls_are_found_in_text() {
        let text = "Vou ler.\n<tool_call>\n{\"name\": \"read_file\", \"arguments\": {\"path\": \"a.py\"}}\n</tool_call>\n\
                    <tool_call><function=edit_file><parameter=path>\nb.py\n</parameter><parameter=new_text>\n    x = 1\n</parameter></function></tool_call>";
        let (rest, calls) = tool_calls_from_text(text).unwrap();
        assert_eq!(rest, "Vou ler.");
        assert_eq!(calls[0].arguments.as_ref().unwrap()["path"], "a.py");
        assert_eq!(calls[1].name, "edit_file");
        assert_eq!(calls[1].arguments.as_ref().unwrap()["new_text"], "    x = 1");
        assert!(tool_calls_from_text("texto <tool_call>isto não é json</tool_call>").is_none());
    }

    #[test]
    fn broken_arguments_never_return_to_the_history() {
        let call = ToolCall::parse("1", "write_file", "{\"path\": \"a");
        assert!(call.arguments.is_err());
        assert_eq!(Message::assistant("", &[call]).tool_calls[0].function.arguments, "{}");
    }
}

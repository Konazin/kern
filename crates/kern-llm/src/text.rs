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

/// Reads the texts of a JSON object while it is still arriving, so a file can be seen as it is written.
#[derive(Default)]
pub struct Fields {
    at: At,
    key: String,
    /// What came after a backslash, while the escape is not complete.
    escape: Option<String>,
    /// First half of a letter that JSON writes in two.
    half: Option<u16>,
}

#[derive(Clone, Copy, Default)]
enum At {
    #[default]
    Between,
    Key,
    Value,
    Text,
    /// A number, a list or an object inside, which are only skipped.
    Other {
        depth: usize,
        quoted: bool,
        escaped: bool,
    },
}

impl Fields {
    /// `on_text` receives the key, more of its text, and whether the text ended.
    pub fn feed(&mut self, part: &str, on_text: &mut dyn FnMut(&str, &str, bool)) {
        let mut text = String::new();
        for letter in part.chars() {
            match self.at {
                At::Between => {
                    if letter == '"' {
                        self.key.clear();
                        self.at = At::Key;
                    }
                }
                At::Key | At::Text => {
                    let ended = letter == '"' && self.escape.is_none();
                    let read = if ended { None } else { self.letter(letter) };
                    if let At::Key = self.at {
                        self.key.extend(read);
                        if ended {
                            self.at = At::Value;
                        }
                        continue;
                    }
                    text.extend(read);
                    if ended {
                        on_text(&self.key, &std::mem::take(&mut text), true);
                        self.at = At::Between;
                    }
                }
                At::Value => match letter {
                    '"' => self.at = At::Text,
                    '{' | '[' => self.at = At::Other { depth: 1, quoted: false, escaped: false },
                    letter if letter == ':' || letter.is_whitespace() => {}
                    _ => self.at = At::Other { depth: 0, quoted: false, escaped: false },
                },
                At::Other { depth, quoted: true, escaped } => {
                    let quoted = escaped || letter != '"';
                    self.at = At::Other { depth, quoted, escaped: !escaped && letter == '\\' };
                }
                At::Other { depth, .. } => {
                    let depth = match letter {
                        '{' | '[' => depth + 1,
                        '}' | ']' => depth.saturating_sub(1),
                        _ => depth,
                    };
                    let ended = depth == 0 && matches!(letter, ',' | '}' | ']');
                    self.at =
                        if ended { At::Between } else { At::Other { depth, quoted: letter == '"', escaped: false } };
                }
            }
        }
        if !text.is_empty() {
            on_text(&self.key, &text, false);
        }
    }

    /// The letter that is ready after this one, if any.
    fn letter(&mut self, letter: char) -> Option<char> {
        let Some(mut escape) = self.escape.take() else {
            if letter == '\\' {
                self.escape = Some(String::new());
                return None;
            }
            return Some(letter);
        };
        if escape.is_empty() && letter != 'u' {
            return Some(match letter {
                'n' => '\n',
                't' => '\t',
                'r' => '\r',
                'b' => '\u{8}',
                'f' => '\u{c}',
                other => other,
            });
        }
        escape.push(letter);
        if escape.len() < 5 {
            self.escape = Some(escape);
            return None;
        }
        let code = u16::from_str_radix(&escape[1..], 16).ok()?;
        if (0xd800..0xdc00).contains(&code) {
            self.half = Some(code);
            return None;
        }
        char::decode_utf16(self.half.take().into_iter().chain([code])).next()?.ok()
    }
}

/// Longest repeated part that counts as going round in circles, and how much of it must be there.
const LONGEST_ROUND: usize = 400;
const ROUNDS: usize = 4000;

/// Whether a text ends by repeating the same thing over and over. Small models do that until something stops them.
pub(crate) fn goes_round(text: &str) -> bool {
    let bytes = text.as_bytes();
    let Some(start) = bytes.len().checked_sub(ROUNDS) else { return false };
    let end = &bytes[start..];
    (1..=LONGEST_ROUND).any(|size| end[size..] == end[..ROUNDS - size])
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
            (pieces(&message.content) + pieces(&message.reasoning_content) + calls) as f64 + 3.8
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
    fn texts_are_read_before_the_json_ends() {
        let json =
            r#"{"path": "a \"b\".py", "n": [1, {"x": "}\\"}], "line": 3, "content": "é\n\t\u00e7\ud83d\ude00 fim"}"#;
        // Whatever the size of the pieces, the result is the same.
        for size in [1, 3, 7, 500] {
            let (mut fields, mut read) = (Fields::default(), Vec::<(String, String, bool)>::new());
            let letters: Vec<char> = json.chars().collect();
            for part in letters.chunks(size) {
                fields.feed(&part.iter().collect::<String>(), &mut |key, text, ended| match read.last_mut() {
                    Some(last) if last.0 == key => {
                        last.1 += text;
                        last.2 = ended;
                    }
                    _ => read.push((key.into(), text.into(), ended)),
                });
            }
            let expected = [("path", "a \"b\".py"), ("content", "é\n\tç😀 fim")];
            assert_eq!(read, expected.map(|(key, text)| (key.to_string(), text.to_string(), true)), "{size}");
        }
    }

    #[test]
    fn a_cut_call_still_tells_its_file() {
        let call = ToolCall::parse("1", "write_file", r#"{"path": "src/a.java", "content": "package com"#);
        assert_eq!((call.text("path").as_deref(), call.text("content")), (Some("src/a.java"), None));
    }

    #[test]
    fn only_endless_repetition_counts_as_going_round() {
        assert!(goes_round(&"não sei, ".repeat(600)));
        assert!(!goes_round(&"ab".repeat(400)));
        let table: String = (0..900).map(|n| format!("    ({n}, \"item\"),\n")).collect();
        assert!(!goes_round(&table));
    }

    #[test]
    fn broken_arguments_never_return_to_the_history() {
        let call = ToolCall::parse("1", "write_file", "{\"path\": \"a");
        assert!(call.arguments.is_err());
        assert_eq!(Message::assistant("", &[call]).tool_calls[0].function.arguments, "{}");
    }
}

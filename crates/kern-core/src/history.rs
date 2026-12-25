//! What stays from a finished request.

use kern_llm::{Message, ToolCall};
use serde::{Deserialize, Serialize};

use crate::budget::{short_arguments, short_result};

/// The latest calls are enough to show how an answer came to be.
const STEPS: usize = 6;

/// Ends an answer that said it did something when nothing was done. The person sees it in the saved conversation.
const FALSE: &str = "[Kern: nothing was created, changed or run in this request]";

/// A finished request. The steps stay, in short form: a small model that only sees itself saying "I created it"
/// learns to say so without doing it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "Saved")]
pub struct Exchange {
    pub question: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<Step>,
    pub answer: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub tool: String,
    /// JSON, with long texts cut.
    pub arguments: String,
    pub result: String,
}

/// Conversations saved before the steps were kept are only pairs.
#[derive(Deserialize)]
#[serde(untagged)]
enum Saved {
    Pair(String, String),
    Full {
        question: String,
        #[serde(default)]
        steps: Vec<Step>,
        answer: String,
    },
}

impl From<Saved> for Exchange {
    fn from(saved: Saved) -> Self {
        match saved {
            Saved::Pair(question, answer) => Self::new(question, answer),
            Saved::Full { question, steps, answer } => Self { question, steps, answer },
        }
    }
}

impl Exchange {
    pub fn new(question: impl Into<String>, answer: impl Into<String>) -> Self {
        Self { question: question.into(), steps: Vec::new(), answer: answer.into() }
    }

    /// `work` holds the messages of the request, where the results come in the order of the calls.
    pub fn finished(question: &str, work: &[Message], answer: &str) -> Self {
        let calls = work.iter().flat_map(|message| &message.tool_calls);
        let results = work.iter().filter(|message| message.tool_call_id.is_some());
        let mut steps: Vec<Step> = calls
            .zip(results)
            .map(|(call, result)| Step {
                tool: call.function.name.clone(),
                arguments: short_arguments(&call.function.arguments).unwrap_or(call.function.arguments.clone()),
                result: short_result(&result.content).unwrap_or(result.content.clone()),
            })
            .collect();
        steps.drain(..steps.len().saturating_sub(STEPS));
        Self { steps, ..Self::new(question, answer) }
    }

    /// Marks an answer that said it did something when nothing was done.
    pub fn mark_false(&mut self) {
        if !self.is_false() {
            self.answer += &format!("\n\n{FALSE}");
        }
    }

    pub fn is_false(&self) -> bool {
        self.answer.ends_with(FALSE)
    }

    /// `number` makes the ids of the calls unique in the conversation.
    pub fn messages(&self, number: usize) -> Vec<Message> {
        let mut messages = vec![Message::user(self.question.clone())];
        for (index, step) in self.steps.iter().enumerate() {
            let call = ToolCall::parse(format!("old{number}_{index}"), step.tool.clone(), &step.arguments);
            messages.push(Message::assistant("", std::slice::from_ref(&call)));
            messages.push(Message::tool(&call, step.result.clone()));
        }
        messages.push(Message::assistant(self.answer.clone(), &[]));
        messages
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_conversations_open_in_both_formats() {
        let old: Exchange = serde_json::from_str(r#"["oi","olá"]"#).unwrap();
        assert_eq!(old, Exchange::new("oi", "olá"));
        let step = Step { tool: "read_file".into(), arguments: "{}".into(), result: "x".into() };
        let new = Exchange { steps: vec![step], ..old };
        assert_eq!(serde_json::from_str::<Exchange>(&serde_json::to_string(&new).unwrap()).unwrap(), new);
    }

    #[test]
    fn a_big_file_does_not_stay_in_the_conversation() {
        let arguments = serde_json::json!({"path": "a.md", "content": "linha\n".repeat(500)}).to_string();
        let call = ToolCall::parse("c", "write_file", &arguments);
        let work = [
            Message::user("cria"),
            Message::assistant("", std::slice::from_ref(&call)),
            Message::tool(&call, "Created a.md"),
        ];
        let kept = Exchange::finished("cria", &work, "Criei.");
        assert_eq!((kept.steps.len(), kept.messages(0).len()), (1, 4));
        assert!(kept.steps[0].arguments.len() < 200 && kept.steps[0].arguments.contains("a.md"));
    }
}

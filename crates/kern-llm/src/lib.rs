//! Conversation with a local model. The rest of Kern only sees [`Backend`], so the desktop can use
//! `llama-server` over HTTP and the phone can embed llama.cpp behind the same trait.

mod gguf;
mod http;
mod machine;
mod server;
mod text;

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use gguf::ModelFile;
pub use http::HttpBackend;
pub use machine::{Card, Machine, Place, Plan};
pub use server::{LocalServer, ServerOptions};
pub use text::{estimate_tokens, tool_calls_from_text};

/// Shared stop flag, checked while waiting for tokens and between tool calls.
#[derive(Clone, Default, Debug)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<WireCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl Message {
    fn new(role: Role, content: impl Into<String>) -> Self {
        Self { role, content: content.into(), tool_calls: Vec::new(), tool_call_id: None, name: None }
    }

    pub fn system(content: impl Into<String>) -> Self {
        Self::new(Role::System, content)
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self::new(Role::User, content)
    }

    pub fn assistant(content: impl Into<String>, calls: &[ToolCall]) -> Self {
        Self { tool_calls: calls.iter().map(WireCall::from).collect(), ..Self::new(Role::Assistant, content) }
    }

    pub fn tool(call: &ToolCall, content: impl Into<String>) -> Self {
        Self { tool_call_id: Some(call.id.clone()), name: Some(call.name.clone()), ..Self::new(Role::Tool, content) }
    }
}

/// A tool call as the chat API stores it in the history.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WireCall {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub function: WireFunction,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WireFunction {
    pub name: String,
    pub arguments: String,
}

impl From<&ToolCall> for WireCall {
    fn from(call: &ToolCall) -> Self {
        // Chat templates parse the arguments again, so broken JSON must never go back into the history.
        let arguments = call.arguments.as_ref().map_or_else(|_| "{}".into(), Value::to_string);
        Self {
            id: call.id.clone(),
            kind: "function".into(),
            function: WireFunction { name: call.name.clone(), arguments },
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// `Err` holds the raw text when the model did not produce a JSON object.
    pub arguments: Result<Value, String>,
}

impl ToolCall {
    pub fn parse(id: impl Into<String>, name: impl Into<String>, raw: &str) -> Self {
        let raw = if raw.trim().is_empty() { "{}" } else { raw };
        let arguments = match serde_json::from_str::<Value>(raw) {
            Ok(value) if value.is_object() => Ok(value),
            _ => Err(raw.to_string()),
        };
        Self { id: id.into(), name: name.into(), arguments }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub prompt: u64,
    pub completion: u64,
}

/// One complete reply from the model.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Turn {
    pub content: String,
    pub reasoning: String,
    pub tool_calls: Vec<ToolCall>,
    pub finish_reason: String,
    pub usage: Usage,
}

impl Turn {
    pub fn is_empty(&self) -> bool {
        self.content.trim().is_empty() && self.tool_calls.is_empty()
    }

    /// The reply hit the output limit before the model was done.
    pub fn cut_off(&self) -> bool {
        self.finish_reason == "length"
    }
}

pub struct Request<'a> {
    pub messages: &'a [Message],
    /// JSON tool schemas; empty when the model should only talk.
    pub tools: &'a [Value],
    pub max_tokens: u32,
    /// `None` leaves the choice to the model's chat template.
    pub thinking: Option<bool>,
    /// The reply has to be a tool call.
    pub must_act: bool,
}

#[derive(Debug)]
pub enum Error {
    Cancelled,
    /// Nothing is answering at the address.
    Unreachable(String),
    /// `llama-server` started, but could not open the model.
    NotOpened {
        /// What it said, when the log tells.
        reason: Option<String>,
        log: PathBuf,
    },
    /// The server answered with an error status.
    Server {
        status: u16,
        message: String,
    },
    /// The connection or the reply broke halfway.
    Broken(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => write!(f, "cancelled"),
            Self::Unreachable(detail) => write!(f, "the model server is not answering ({detail})"),
            Self::NotOpened { reason: Some(reason), .. } => {
                write!(f, "llama-server could not open the model: {reason}")
            }
            Self::NotOpened { reason: None, log } => {
                write!(f, "llama-server could not open the model; see {}", log.display())
            }
            Self::Server { status, message } => write!(f, "the model server answered {status}: {message}"),
            Self::Broken(detail) => write!(f, "the reply was interrupted ({detail})"),
        }
    }
}

impl std::error::Error for Error {}

pub trait Backend: Send + Sync {
    /// Ask for one reply. `on_text` receives visible text as it arrives, never private reasoning.
    fn chat(&self, request: &Request, cancel: &Cancel, on_text: &mut dyn FnMut(&str)) -> Result<Turn, Error>;

    /// Asks a question on the side, without disturbing the conversation. Returns how likely "yes" is against "no",
    /// or `None` when the backend cannot tell or the model wants to say something else.
    fn yes_or_no(&self, _messages: &[Message], _cancel: &Cancel) -> Option<f64> {
        None
    }

    /// Exact prompt size with the model's own template, or `None` when the backend cannot tell.
    fn count_prompt(&self, messages: &[Message], tools: &[Value]) -> Option<usize>;

    /// Size of the context window in tokens, or `None` when unknown.
    fn context_window(&self) -> Option<usize>;

    fn model_name(&self) -> Option<String>;
}

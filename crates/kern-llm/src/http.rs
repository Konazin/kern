//! OpenAI-style client for `llama-server`, with its extra endpoints for exact token counts.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::sync::OnceLock;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use ureq::Agent;

use crate::text::{ThinkFilter, goes_round};
use crate::{Abilities, Backend, Cancel, Error, Message, Piece, Request, Thinking, ToolCall, Turn};

const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
/// Longest silence accepted from the server. A long prompt on a CPU can take minutes before the first token.
const SILENCE_LIMIT: Duration = Duration::from_secs(600);
/// Longest wait for a question on the side, which is short even for a processor.
const QUESTION_TIMEOUT: Duration = Duration::from_secs(90);
/// The conversation and the questions on the side live in different slots, so none erases the cache of the other.
/// A server with a single slot uses it for both.
const CONVERSATION: u8 = 0;
const QUESTION: u8 = 1;
const CANCEL_POLL: Duration = Duration::from_millis(50);

pub struct HttpBackend {
    root: String,
    probe: Agent,
    stream: Agent,
    props: OnceLock<Option<Value>>,
}

impl HttpBackend {
    /// `url` may point at the server root or at its `/v1` path.
    pub fn new(url: &str) -> Self {
        let url = url.trim_end_matches('/');
        let agent = |config: ureq::config::ConfigBuilder<ureq::typestate::AgentScope>| -> Agent {
            // The server may close an idle connection just as it is reused, and the request would be lost.
            config.http_status_as_error(false).max_idle_connections(0).build().into()
        };
        Self {
            root: url.strip_suffix("/v1").unwrap_or(url).to_string(),
            probe: agent(Agent::config_builder().timeout_global(Some(PROBE_TIMEOUT))),
            stream: agent(Agent::config_builder().timeout_connect(Some(PROBE_TIMEOUT))),
            props: OnceLock::new(),
        }
    }

    pub fn url(&self) -> &str {
        &self.root
    }

    /// True once the model is loaded and the server accepts requests.
    pub fn healthy(&self) -> bool {
        self.probe.get(format!("{}/health", self.root)).call().is_ok_and(|r| r.status().is_success())
    }

    fn post(&self, path: &str, body: &Value) -> Option<Value> {
        let mut response = self.probe.post(format!("{}{path}", self.root)).send_json(body).ok()?;
        if !response.status().is_success() {
            return None;
        }
        serde_json::from_str(&response.body_mut().read_to_string().ok()?).ok()
    }

    fn props(&self) -> Option<&Value> {
        self.props
            .get_or_init(|| {
                let mut response = self.probe.get(format!("{}/props", self.root)).call().ok()?;
                if !response.status().is_success() {
                    return None;
                }
                serde_json::from_str(&response.body_mut().read_to_string().ok()?).ok()
            })
            .as_ref()
    }
}

fn payload(request: &Request, abilities: Option<&Abilities>) -> Value {
    let mut body = json!({
        "messages": request.messages,
        "max_tokens": request.max_tokens,
        "stream": true,
        "stream_options": {"include_usage": true},
        "id_slot": CONVERSATION,
    });
    if !request.tools.is_empty() {
        body["tools"] = json!(request.tools);
        body["tool_choice"] = json!(if request.must_act { "required" } else { "auto" });
    }
    match abilities {
        Some(abilities) => abilities.ask(request.thinking, &mut body),
        None => body["chat_template_kwargs"] = json!({"enable_thinking": request.thinking != Thinking::Off}),
    }
    body
}

impl Backend for HttpBackend {
    fn chat(&self, request: &Request, cancel: &Cancel, on_piece: &mut dyn FnMut(Piece)) -> Result<Turn, Error> {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let (sender, receiver) = mpsc::channel::<Result<String, Error>>();
        let (agent, url) = (self.stream.clone(), format!("{}/v1/chat/completions", self.root));
        let body = payload(request, self.abilities().as_ref());
        // The blocking read lives in its own thread so a stop request is noticed even before the first
        // token. When the receiver goes away the next send fails and the connection is dropped, which
        // makes the server stop generating.
        thread::spawn(move || read_events(&agent, &url, &body, &sender));

        let mut reply = Assembler::default();
        let mut silence = Duration::ZERO;
        loop {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            match receiver.recv_timeout(CANCEL_POLL) {
                Ok(Ok(data)) => {
                    silence = Duration::ZERO;
                    if data == "[DONE]" {
                        break;
                    }
                    reply.feed(&data, on_piece)?;
                    if reply.goes_round() {
                        reply.turn.finish_reason = "length".into();
                        break;
                    }
                }
                Ok(Err(error)) => return Err(error),
                Err(RecvTimeoutError::Timeout) => {
                    silence += CANCEL_POLL;
                    if silence >= SILENCE_LIMIT {
                        return Err(Error::Broken("no data for 10 minutes".into()));
                    }
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        reply.finish(on_piece)
    }

    fn yes_or_no(&self, messages: &[Message], cancel: &Cancel) -> Option<f64> {
        let body = json!({
            "messages": messages,
            "max_tokens": 1,
            "temperature": 0,
            "logprobs": true,
            "top_logprobs": 20,
            "id_slot": QUESTION,
            "chat_template_kwargs": {"enable_thinking": false},
        });
        let (sender, receiver) = mpsc::channel();
        let (agent, url) = (self.stream.clone(), format!("{}/v1/chat/completions", self.root));
        thread::spawn(move || {
            let answer = agent.post(url).send_json(body).ok().filter(|r| r.status().is_success());
            let _ = sender.send(answer.and_then(|mut response| response.body_mut().read_to_string().ok()));
        });
        let since = Instant::now();
        while !cancel.is_cancelled() && since.elapsed() < QUESTION_TIMEOUT {
            match receiver.recv_timeout(CANCEL_POLL) {
                Ok(text) => return yes_share(&serde_json::from_str(&text?).ok()?),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return None,
            }
        }
        None
    }

    fn count_prompt(&self, messages: &[Message], tools: &[Value]) -> Option<usize> {
        let mut body = json!({"messages": messages, "add_generation_prompt": true});
        if !tools.is_empty() {
            body["tools"] = json!(tools);
        }
        if let Some(abilities) = self.abilities() {
            body["chat_template_kwargs"] = Value::Object(abilities.kept());
        }
        let rendered = self.post("/apply-template", &body)?;
        let tokens = self.post("/tokenize", &json!({"content": rendered.get("prompt")?.as_str()?}))?;
        Some(tokens.get("tokens")?.as_array()?.len())
    }

    fn context_window(&self) -> Option<usize> {
        let window = self.props()?.pointer("/default_generation_settings/n_ctx")?.as_u64()?;
        (window > 0).then_some(window as usize)
    }

    fn model_name(&self) -> Option<String> {
        let props = self.props()?;
        let named = |key: &str| props.get(key).and_then(Value::as_str).filter(|name| !name.is_empty());
        let name = named("model_alias").or_else(|| named("model_path"))?;
        Some(name.rsplit(['/', '\\']).next().unwrap_or(name).to_string())
    }

    fn abilities(&self) -> Option<Abilities> {
        Abilities::read(self.props()?)
    }
}

fn read_events(agent: &Agent, url: &str, body: &Value, sender: &mpsc::Sender<Result<String, Error>>) {
    let mut response = match agent.post(url).send_json(body) {
        Ok(response) => response,
        Err(error) => {
            let _ = sender.send(Err(Error::Unreachable(error.to_string())));
            return;
        }
    };
    if !response.status().is_success() {
        let status = response.status().as_u16();
        let text = response.body_mut().read_to_string().unwrap_or_default();
        let _ = sender.send(Err(Error::Server { status, message: error_message(&text) }));
        return;
    }
    let mut reader = BufReader::new(response.into_body().into_reader());
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) => return,
            Ok(_) => {}
            Err(error) => {
                let _ = sender.send(Err(Error::Broken(error.to_string())));
                return;
            }
        }
        let text = String::from_utf8_lossy(&line);
        if let Some(data) = text.trim().strip_prefix("data:")
            && sender.send(Ok(data.trim().to_string())).is_err()
        {
            return;
        }
    }
}

/// How much of "yes or no" is "yes", from the odds of the first token.
fn yes_share(reply: &Value) -> Option<f64> {
    let odds = reply.pointer("/choices/0/logprobs/content/0/top_logprobs")?.as_array()?;
    let share = |word: &str| -> f64 {
        let is_word = |odd: &&Value| {
            odd.get("token").and_then(Value::as_str).is_some_and(|token| token.trim().eq_ignore_ascii_case(word))
        };
        odds.iter().filter(is_word).filter_map(|odd| Some(odd.get("logprob")?.as_f64()?.exp())).sum()
    };
    let (yes, no) = (share("yes"), share("no"));
    // A model that would rather say something else did not understand the question.
    (yes + no >= 0.5).then_some(yes / (yes + no))
}

fn error_message(body: &str) -> String {
    let message = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|value| value.pointer("/error/message").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_else(|| body.trim().to_string());
    message.chars().take(400).collect()
}

/// Puts the streamed pieces of one reply back together.
#[derive(Default)]
struct Assembler {
    turn: Turn,
    calls: BTreeMap<u64, (String, String, String)>,
    filter: ThinkFilter,
    /// Bytes that arrived since the last look for endless repetition.
    unchecked: usize,
}

/// Looking costs a little, so it is not done at each token.
const CHECK_EVERY: usize = 1000;

impl Assembler {
    fn feed(&mut self, data: &str, on_piece: &mut dyn FnMut(Piece)) -> Result<(), Error> {
        let Ok(chunk) = serde_json::from_str::<Value>(data) else { return Ok(()) };
        if let Some(message) = chunk.pointer("/error/message").and_then(Value::as_str) {
            return Err(Error::Broken(message.to_string()));
        }
        if let Some(usage) = chunk.get("usage").filter(|usage| usage.is_object()) {
            let count = |key: &str| usage.get(key).and_then(Value::as_u64).unwrap_or(0);
            self.turn.usage.prompt = count("prompt_tokens");
            self.turn.usage.completion = count("completion_tokens");
        }
        let Some(choice) = chunk.pointer("/choices/0") else { return Ok(()) };
        if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
            self.turn.finish_reason = reason.to_string();
        }
        let Some(delta) = choice.get("delta") else { return Ok(()) };
        if let Some(reasoning) = delta.get("reasoning_content").and_then(Value::as_str) {
            self.unchecked += reasoning.len();
            self.turn.reasoning.push_str(reasoning);
            on_piece(Piece::Thought(reasoning));
        }
        if let Some(content) = delta.get("content").and_then(Value::as_str) {
            self.unchecked += content.len();
            let (public, private) = self.filter.feed(content);
            self.accept(&public, &private, on_piece);
        }
        for part in delta.get("tool_calls").and_then(Value::as_array).into_iter().flatten() {
            let index = part.get("index").and_then(Value::as_u64).unwrap_or(0);
            let (id, name, arguments) = self.calls.entry(index).or_default();
            if let Some(value) = part.get("id").and_then(Value::as_str)
                && id.is_empty()
            {
                id.push_str(value);
            }
            if let Some(value) = part.pointer("/function/name").and_then(Value::as_str) {
                name.push_str(value);
            }
            let before = arguments.len();
            match part.pointer("/function/arguments") {
                Some(Value::String(value)) => arguments.push_str(value),
                Some(value @ Value::Object(_)) => arguments.push_str(&value.to_string()),
                _ => {}
            }
            self.unchecked += arguments.len() - before;
            on_piece(Piece::Call { index: index as usize, name, arguments: &arguments[before..] });
        }
        Ok(())
    }

    fn goes_round(&mut self) -> bool {
        if self.unchecked < CHECK_EVERY {
            return false;
        }
        self.unchecked = 0;
        let latest = self.calls.last_key_value().map(|(_, (.., arguments))| arguments);
        latest.into_iter().chain([&self.turn.content, &self.turn.reasoning]).any(|text| goes_round(text))
    }

    fn accept(&mut self, public: &str, private: &str, on_piece: &mut dyn FnMut(Piece)) {
        if !private.is_empty() {
            self.turn.reasoning.push_str(private);
            on_piece(Piece::Thought(private));
        }
        if !public.is_empty() {
            self.turn.content.push_str(public);
            on_piece(Piece::Text(public));
        }
    }

    fn finish(mut self, on_piece: &mut dyn FnMut(Piece)) -> Result<Turn, Error> {
        let (public, private) = self.filter.finish();
        self.accept(&public, &private, on_piece);
        if self.turn.finish_reason.is_empty() {
            // Without this check a dropped connection would look like a short but complete answer.
            return Err(Error::Broken("the server closed the connection early".into()));
        }
        self.turn.tool_calls = self
            .calls
            .into_iter()
            .map(|(index, (id, name, arguments))| {
                let id = if id.is_empty() { format!("call_{index}") } else { id };
                ToolCall::parse(id, name, &arguments)
            })
            .collect();
        Ok(self.turn)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_odds_of_yes_ignore_case_and_need_an_answer() {
        let reply = |odds: &[(&str, f64)]| {
            let odds: Vec<Value> =
                odds.iter().map(|(token, odd)| json!({"token": token, "logprob": odd.ln()})).collect();
            yes_share(&json!({"choices": [{"logprobs": {"content": [{"top_logprobs": odds}]}}]}))
        };
        let share = reply(&[("yes", 0.5), (" Yes", 0.1), ("no", 0.2), ("The", 0.1)]).unwrap();
        assert!((share - 0.75).abs() < 1e-9);
        assert_eq!(reply(&[("The", 0.9), ("yes", 0.1)]), None);
        assert_eq!(yes_share(&json!({"choices": [{"message": {"content": "yes"}}]})), None);
    }
}

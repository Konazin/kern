//! Optional experiment trace. Off by default; no new model calls or tool permissions.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use kern_core::Event;
use kern_llm::{Abilities, Backend, Cancel, Error, HttpBackend, Message, Piece, Request, Turn};
use serde_json::{Value, json};

pub struct Trace {
    file: Mutex<File>,
    started: Instant,
}

impl Trace {
    pub fn open(path: &Path) -> io::Result<Arc<Self>> {
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        Ok(Arc::new(Self { file: Mutex::new(options.open(path)?), started: Instant::now() }))
    }

    pub fn record(&self, mut value: Value) {
        value["elapsed_ms"] = json!(self.started.elapsed().as_millis() as u64);
        let mut file = self.file.lock().unwrap();
        let result = serde_json::to_writer(&mut *file, &value)
            .map_err(io::Error::other)
            .and_then(|()| file.write_all(b"\n"))
            .and_then(|()| file.flush());
        if let Err(error) = result {
            eprintln!("experiment trace write failed: {error}");
        }
    }

    pub fn event(&self, event: &Event) {
        let value = match event {
            Event::Thinking { context_used, context_window } => {
                json!({"kind": "thinking", "context_used": context_used, "context_window": context_window})
            }
            Event::ToolStarted { name, target } => json!({"kind": "tool_start", "name": name, "target": target}),
            Event::ToolFinished { name, target, status, summary, seconds } => {
                json!({"kind": "tool_end", "name": name, "target": target, "status": format!("{status:?}"),
                    "summary": format!("{summary:?}"), "seconds": seconds})
            }
            Event::VerifyStarted { builds } => json!({"kind": "verify_start", "builds": builds}),
            Event::VerifyFinished(check) => json!({"kind": "verify_end", "ok": check.ok, "builds": check.builds,
                "command": check.command, "output": check.output, "seconds": check.seconds}),
            Event::VerifySkipped => json!({"kind": "verify_skipped"}),
            Event::Compacted { before, after } => json!({"kind": "compacted", "before": before, "after": after}),
            _ => return, // Full requests and responses are recorded once, not per token.
        };
        self.record(value);
    }
}

pub struct TraceBackend {
    inner: HttpBackend,
    trace: Arc<Trace>,
}

impl TraceBackend {
    pub fn new(inner: HttpBackend, trace: Arc<Trace>) -> Self {
        Self { inner, trace }
    }
}

impl Backend for TraceBackend {
    fn chat(&self, request: &Request, cancel: &Cancel, on_piece: &mut dyn FnMut(Piece)) -> Result<Turn, Error> {
        self.trace.record(json!({"kind": "request", "messages": request.messages, "tools": request.tools,
            "max_tokens": request.max_tokens, "thinking": request.thinking.code(), "must_act": request.must_act}));
        let result = self.inner.chat(request, cancel, on_piece);
        match &result {
            Ok(turn) => {
                let calls: Vec<_> = turn
                    .tool_calls
                    .iter()
                    .map(|call| {
                        json!({
                            "id": call.id, "name": call.name, "arguments": call.arguments.as_ref().ok(),
                            "invalid_arguments": call.arguments.as_ref().err(),
                        })
                    })
                    .collect();
                self.trace.record(json!({"kind": "response", "content": turn.content, "reasoning": turn.reasoning,
                    "calls": calls, "finish_reason": turn.finish_reason, "prompt_tokens": turn.usage.prompt,
                    "completion_tokens": turn.usage.completion}));
            }
            Err(error) => self.trace.record(json!({"kind": "response_error", "error": error.to_string()})),
        }
        result
    }

    fn yes_or_no(&self, messages: &[Message], cancel: &Cancel) -> Option<f64> {
        let result = self.inner.yes_or_no(messages, cancel);
        self.trace.record(json!({"kind": "classifier", "messages": messages, "yes_probability": result}));
        result
    }

    fn count_prompt(&self, messages: &[Message], tools: &[Value]) -> Option<usize> {
        self.inner.count_prompt(messages, tools)
    }

    fn context_window(&self) -> Option<usize> {
        self.inner.context_window()
    }

    fn model_name(&self) -> Option<String> {
        self.inner.model_name()
    }

    fn abilities(&self) -> Option<Abilities> {
        self.inner.abilities()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trace_does_not_overwrite_and_each_record_is_json() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("trace.jsonl");
        let log = Trace::open(&path).unwrap();
        log.record(json!({"kind": "run_start", "profile": "A"}));
        log.record(json!({"kind": "run_end"}));
        assert!(Trace::open(&path).is_err());
        let records: Vec<Value> = std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0]["kind"], "run_start");
        assert_eq!(records[1]["kind"], "run_end");
    }
}

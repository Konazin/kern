//! Client of MCP servers that run on this computer and talk through their input and output. It speaks the 2026-07-28
//! version and falls back to the older ones that start with `initialize`.
//!
//! A server costs memory, so the list of its tools is kept on the disk and it only starts when one of them is called.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::thread;
use std::time::{Duration, Instant};
use std::{fs, io};

use kern_llm::Cancel;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::external::ExternalTool;
use crate::journal::fingerprint;
use crate::process;

const MODERN: &str = "2026-07-28";
const OLD: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
/// The first start may have to download the server.
const START: Duration = Duration::from_secs(90);
/// An old server may ignore the first question, so after this the old one is asked too.
const PATIENCE: Duration = Duration::from_secs(4);
const CALL: Duration = Duration::from_secs(120);
/// A server that nobody uses for this long is closed, to give the memory back.
const IDLE: Duration = Duration::from_secs(300);
const POLL: Duration = Duration::from_millis(40);
/// A line larger than this is a broken server, not an answer.
const LINE: u64 = 32 << 20;

/// How to start a server.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ServerConfig {
    pub command: String,
    pub args: Vec<String>,
    /// Added to the few variables that every command gets. `$NAME` copies one from Kern's own environment.
    pub env: BTreeMap<String, String>,
    /// Only these tools, when it is not empty.
    pub tools: Vec<String>,
}

/// What a server said about one tool.
#[derive(Clone, Debug, Deserialize, Serialize)]
struct Described {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(rename = "inputSchema", default)]
    parameters: Value,
    #[serde(default)]
    annotations: Option<Value>,
}

#[derive(Deserialize, Serialize)]
struct Saved {
    modern: bool,
    tools: Vec<Described>,
}

/// One server of one project. The process starts by itself and stops when it is idle or dropped.
pub struct Server {
    name: String,
    config: ServerConfig,
    folder: PathBuf,
    /// Where the list of tools is kept.
    saved: PathBuf,
    running: Mutex<Option<Connection>>,
}

impl Server {
    pub fn new(name: &str, config: &ServerConfig, project: &Path, data: &Path) -> Arc<Self> {
        // Another command line may have other tools. The variables stay out, since they may be secrets.
        let key = format!("{name}\0{}\0{}", config.command, config.args.join("\0"));
        let saved = data.join("mcp").join(format!("{}.json", &fingerprint(key.as_bytes())[..16]));
        Arc::new(Self {
            name: name.into(),
            config: config.clone(),
            folder: project.into(),
            saved,
            running: Mutex::default(),
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// The tools it had last time. `None` when it never ran.
    pub fn known_tools(self: &Arc<Self>) -> Option<Vec<Arc<dyn ExternalTool>>> {
        Some(self.wrap(self.load()?.tools))
    }

    /// Starts the server to learn its tools.
    pub fn learn_tools(self: &Arc<Self>, cancel: &Cancel) -> Result<Vec<Arc<dyn ExternalTool>>, String> {
        drop(self.connect(cancel)?);
        self.known_tools().ok_or_else(|| "the list of tools could not be saved".into())
    }

    fn wrap(self: &Arc<Self>, tools: Vec<Described>) -> Vec<Arc<dyn ExternalTool>> {
        let wanted = |tool: &Described| self.config.tools.is_empty() || self.config.tools.contains(&tool.name);
        let tools = tools.into_iter().filter(wanted);
        tools.map(|tool| Arc::new(Tool { server: self.clone(), tool }) as Arc<dyn ExternalTool>).collect()
    }

    fn load(&self) -> Option<Saved> {
        serde_json::from_slice(&fs::read(&self.saved).ok()?).ok()
    }

    /// The running server, started when needed.
    fn connect(self: &Arc<Self>, cancel: &Cancel) -> Result<MutexGuard<'_, Option<Connection>>, String> {
        let mut running = self.running.lock().unwrap();
        if running.as_mut().is_some_and(|connection| !connection.alive()) {
            *running = None;
        }
        if running.is_none() {
            let before = self.load().map(|saved| saved.modern);
            let mut connection = Connection::open(&self.config, &self.folder, before, cancel)?;
            let tools = connection.list(cancel)?;
            let saved = Saved { modern: connection.modern, tools };
            fs::create_dir_all(self.saved.parent().unwrap_or(Path::new(".")))
                .and_then(|()| fs::write(&self.saved, serde_json::to_vec(&saved)?))
                .map_err(|error| format!("{}: {error}", self.saved.display()))?;
            *running = Some(connection);
            let server = Arc::downgrade(self);
            thread::spawn(move || close_when_idle(&server));
        }
        Ok(running)
    }
}

fn close_when_idle(server: &Weak<Server>) {
    loop {
        thread::sleep(IDLE / 10);
        let Some(server) = server.upgrade() else { return };
        let mut running = server.running.lock().unwrap();
        match running.as_ref() {
            None => return,
            Some(connection) if connection.used.elapsed() > IDLE => {
                *running = None;
                return;
            }
            Some(_) => {}
        }
    }
}

struct Tool {
    server: Arc<Server>,
    tool: Described,
}

impl ExternalTool for Tool {
    fn source(&self) -> &str {
        &self.server.name
    }

    fn name(&self) -> &str {
        &self.tool.name
    }

    fn description(&self) -> &str {
        &self.tool.description
    }

    fn parameters(&self) -> Value {
        self.tool.parameters.clone()
    }

    fn reads_only(&self) -> bool {
        self.tool.annotations.as_ref().and_then(|hints| hints.get("readOnlyHint")?.as_bool()).unwrap_or(false)
    }

    fn call(&self, arguments: &Value, cancel: &Cancel) -> Result<String, String> {
        let mut running = self.server.connect(cancel)?;
        let connection = running.as_mut().ok_or("the server stopped")?;
        let result =
            connection.ask("tools/call", json!({"name": self.tool.name, "arguments": arguments}), CALL, cancel);
        connection.used = Instant::now();
        let result = result.map_err(|error| error.to_string())?;
        let text = text_of(&result);
        if result.get("isError").and_then(Value::as_bool) == Some(true) { Err(text) } else { Ok(text) }
    }
}

/// What the model can read of an answer.
fn text_of(result: &Value) -> String {
    let parts = result.get("content").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let text: Vec<String> = parts
        .iter()
        .map(|part| {
            let field = |path: &str| part.pointer(path).and_then(Value::as_str);
            match field("/type").unwrap_or_default() {
                "text" => field("/text").unwrap_or_default().into(),
                "resource" => field("/resource/text").or(field("/resource/uri")).unwrap_or_default().into(),
                "resource_link" => field("/uri").unwrap_or_default().into(),
                kind => format!("[{kind} left out]"),
            }
        })
        .collect();
    if !text.is_empty() {
        return text.join("\n");
    }
    result.get("structuredContent").map_or_else(|| "Done, without an answer.".into(), Value::to_string)
}

#[derive(Debug)]
enum Failure {
    Cancelled,
    Late,
    /// The server closed, with the last thing it complained about.
    Closed(String),
    /// Answered with an error of the protocol.
    Refused {
        id: u64,
        code: i64,
        message: String,
    },
    Broken(String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => write!(f, "cancelled"),
            Self::Late => write!(f, "the server took too long to answer"),
            Self::Closed(said) if said.is_empty() => write!(f, "the server closed"),
            Self::Closed(said) => write!(f, "the server closed: {said}"),
            Self::Refused { code, message, .. } => write!(f, "{message} ({code})"),
            Self::Broken(why) => write!(f, "{why}"),
        }
    }
}

struct Connection {
    child: Child,
    /// `None` after it was closed, which is how a server learns that it should leave.
    input: Option<ChildStdin>,
    lines: Receiver<Value>,
    /// The end of what it wrote to its error output.
    complaints: Arc<Mutex<String>>,
    modern: bool,
    next: u64,
    used: Instant,
}

impl Connection {
    /// `before` is which kind of server it was last time.
    fn open(config: &ServerConfig, folder: &Path, before: Option<bool>, cancel: &Cancel) -> Result<Self, String> {
        let mut connection = Self::start(config, folder)?;
        let greeting = match before {
            Some(false) => connection.greet_old(cancel),
            _ => match connection.greet(cancel) {
                // Some old servers leave when the first message is not the one they know.
                Err(Failure::Closed(_)) => {
                    connection = Self::start(config, folder)?;
                    connection.greet_old(cancel)
                }
                other => other,
            },
        };
        greeting.map_err(|error| error.to_string())?;
        Ok(connection)
    }

    fn start(config: &ServerConfig, folder: &Path) -> Result<Self, String> {
        let program = process::find_program(&config.command, folder)
            .ok_or_else(|| format!("program not found: {}", config.command))?;
        let mut command = Command::new(program);
        command.args(&config.args).current_dir(folder).env_clear().envs(process::environment());
        for (key, value) in &config.env {
            match value.strip_prefix('$') {
                Some(name) => {
                    command.env(key, std::env::var_os(name).ok_or_else(|| format!("the variable {name} is not set"))?);
                }
                None => {
                    command.env(key, value);
                }
            }
        }
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut child = command.spawn().map_err(|error| error.to_string())?;
        let (input, output, errors) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
        let (Some(output), Some(errors)) = (output, errors) else { return Err("the server has no output".into()) };

        let (sender, lines) = mpsc::channel();
        thread::spawn(move || {
            let mut reader = BufReader::new(output);
            let mut line = Vec::new();
            while (&mut reader).take(LINE).read_until(b'\n', &mut line).is_ok_and(|size| size > 0) {
                // Whatever is not a message, such as a greeting for people, is passed over.
                if let Ok(message) = serde_json::from_slice(&line)
                    && sender.send(message).is_err()
                {
                    return;
                }
                line.clear();
            }
        });
        let complaints = Arc::new(Mutex::new(String::new()));
        let kept = complaints.clone();
        thread::spawn(move || {
            for line in BufReader::new(errors).split(b'\n').map_while(Result::ok) {
                let line = String::from_utf8_lossy(&line).trim().chars().take(300).collect::<String>();
                if !line.is_empty() {
                    *kept.lock().unwrap() = line;
                }
            }
        });
        Ok(Self { child, input, lines, complaints, modern: false, next: 0, used: Instant::now() })
    }

    fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// Finds out which kind of server this is.
    fn greet(&mut self, cancel: &Cancel) -> Result<(), Failure> {
        self.modern = true;
        let discover = self.send("server/discover", json!({}))?;
        let started = Instant::now();
        let mut old = None;
        loop {
            let limit = if old.is_none() { PATIENCE } else { START };
            match self.answer(&[Some(discover), old], limit.saturating_sub(started.elapsed()), cancel) {
                Ok((id, result)) if id == discover => return self.accept(&result, cancel),
                Ok((_, result)) => return self.accept_old(&result),
                // It knows this way of talking but not this version, and nothing older will do either.
                Err(Failure::Refused { code: -32022, message, .. }) => {
                    return Err(Failure::Broken(format!("it speaks other versions of MCP: {message}")));
                }
                Err(Failure::Refused { .. } | Failure::Late) if old.is_none() => old = Some(self.send_old()?),
                // The answer to the first question came after the old one was sent.
                Err(Failure::Refused { id, .. }) if Some(id) != old => {}
                Err(error) => return Err(error),
            }
        }
    }

    fn accept(&mut self, result: &Value, cancel: &Cancel) -> Result<(), Failure> {
        let versions = result.get("supportedVersions").and_then(Value::as_array);
        let has = |version: &str| versions.is_some_and(|list| list.iter().any(|v| v.as_str() == Some(version)));
        if has(MODERN) {
            self.modern = true;
            return Ok(());
        }
        if OLD.iter().any(|version| has(version)) {
            return self.greet_old(cancel);
        }
        Err(Failure::Broken("it speaks no version of MCP that Kern knows".into()))
    }

    fn send_old(&mut self) -> Result<u64, Failure> {
        self.modern = false;
        self.send("initialize", json!({"protocolVersion": OLD[0], "capabilities": {}, "clientInfo": client()}))
    }

    fn greet_old(&mut self, cancel: &Cancel) -> Result<(), Failure> {
        let id = self.send_old()?;
        let (_, result) = self.answer(&[Some(id)], START, cancel)?;
        self.accept_old(&result)
    }

    fn accept_old(&mut self, result: &Value) -> Result<(), Failure> {
        let version = result.get("protocolVersion").and_then(Value::as_str).unwrap_or_default();
        if !OLD.contains(&version) {
            return Err(Failure::Broken(format!("it speaks an unknown version of MCP: '{version}'")));
        }
        self.write(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
    }

    fn list(&mut self, cancel: &Cancel) -> Result<Vec<Described>, String> {
        let mut tools = Vec::new();
        let mut page = json!({});
        // A server that never ends its list stops here.
        for _ in 0..100 {
            let result = self.ask("tools/list", page, START, cancel).map_err(|error| error.to_string())?;
            let list = result.get("tools").and_then(Value::as_array).cloned().unwrap_or_default();
            // One badly described tool does not take the others with it.
            tools.extend(list.into_iter().filter_map(|tool| serde_json::from_value::<Described>(tool).ok()));
            match result.get("nextCursor").and_then(Value::as_str) {
                Some(cursor) => page = json!({ "cursor": cursor }),
                None => break,
            }
        }
        Ok(tools)
    }

    fn ask(&mut self, method: &str, params: Value, limit: Duration, cancel: &Cancel) -> Result<Value, Failure> {
        let id = self.send(method, params)?;
        let result = self.answer(&[Some(id)], limit, cancel);
        if matches!(result, Err(Failure::Cancelled | Failure::Late)) {
            let params = self.signed(json!({"requestId": id}));
            let _ = self.write(&json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": params}));
        }
        let (_, result) = result?;
        match result.get("resultType").and_then(Value::as_str) {
            None | Some("complete") => Ok(result),
            Some("input_required") => {
                Err(Failure::Broken("the server wants to ask the user something, which Kern cannot do".into()))
            }
            Some(other) => Err(Failure::Broken(format!("the server sent an unknown kind of answer: '{other}'"))),
        }
    }

    /// Sends a request and returns its number.
    fn send(&mut self, method: &str, params: Value) -> Result<u64, Failure> {
        self.next += 1;
        let params = self.signed(params);
        self.write(&json!({"jsonrpc": "2.0", "id": self.next, "method": method, "params": params}))?;
        Ok(self.next)
    }

    /// Since 2026-07-28 there is no greeting, so every message says who is talking.
    fn signed(&self, mut params: Value) -> Value {
        if self.modern {
            params["_meta"] = json!({
                "io.modelcontextprotocol/protocolVersion": MODERN,
                "io.modelcontextprotocol/clientInfo": client(),
                "io.modelcontextprotocol/clientCapabilities": {},
            });
        }
        params
    }

    fn write(&mut self, message: &Value) -> Result<(), Failure> {
        let line = format!("{message}\n");
        let input = self.input.as_mut().ok_or_else(|| Failure::Closed(String::new()))?;
        input.write_all(line.as_bytes()).and_then(|()| input.flush()).map_err(|error| match error.kind() {
            io::ErrorKind::BrokenPipe => self.closed(),
            _ => Failure::Broken(error.to_string()),
        })
    }

    fn closed(&self) -> Failure {
        thread::sleep(POLL); // the reason may still be on its way
        Failure::Closed(self.complaints.lock().unwrap().clone())
    }

    /// Waits for the answer to one of these requests.
    fn answer(&mut self, ids: &[Option<u64>], limit: Duration, cancel: &Cancel) -> Result<(u64, Value), Failure> {
        let started = Instant::now();
        loop {
            if cancel.is_cancelled() {
                return Err(Failure::Cancelled);
            }
            let mut message = match self.lines.recv_timeout(POLL) {
                Ok(message) => message,
                Err(RecvTimeoutError::Timeout) if started.elapsed() > limit => return Err(Failure::Late),
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return Err(self.closed()),
            };
            if let Some(method) = message.get("method").and_then(Value::as_str) {
                // Old servers may ask things too. The rest are notices.
                if let Some(id) = message.get("id") {
                    let reply = match method {
                        "ping" => json!({"jsonrpc": "2.0", "id": id, "result": {}}),
                        _ => json!({"jsonrpc": "2.0", "id": id,
                                    "error": {"code": -32601, "message": "Kern does not do this"}}),
                    };
                    self.write(&reply)?;
                }
                continue;
            }
            let id = message.get("id").and_then(Value::as_u64);
            // An error without a number is about something it could not read, so it is about what is waiting.
            let waited = ids.iter().flatten().find(|waited| id.is_none_or(|id| id == **waited));
            let Some(&waited) = waited else { continue };
            if let Some(error) = message.get("error") {
                let code = error.get("code").and_then(Value::as_i64).unwrap_or_default();
                let message = error.get("message").and_then(Value::as_str).unwrap_or("it failed");
                return Err(Failure::Refused { id: waited, code, message: message.into() });
            }
            if id.is_some() {
                return Ok((waited, message.get_mut("result").map(Value::take).unwrap_or_default()));
            }
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.input = None;
        let started = Instant::now();
        while started.elapsed() < Duration::from_millis(500) {
            if !self.alive() {
                break;
            }
            thread::sleep(POLL);
        }
        // It may have left behind other processes, as `npx` does.
        process::stop_tree(&mut self.child);
        let _ = self.child.wait();
    }
}

fn client() -> Value {
    json!({"name": "kern", "version": env!("CARGO_PKG_VERSION")})
}

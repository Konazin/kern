//! Drives the real HTTP client against a scripted server on a local socket.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

use kern_llm::{Backend, Cancel, Endpoint, Error, HttpBackend, Message, Piece, Request, Thinking};

/// The first line and the body.
fn read_request(stream: &TcpStream) -> (String, String) {
    let mut reader = BufReader::new(stream);
    let (mut length, mut line, mut first) = (0, String::new(), String::new());
    reader.read_line(&mut first).unwrap();
    while reader.read_line(&mut line).unwrap() > 2 {
        if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
        line.clear();
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    (first, String::from_utf8(body).unwrap())
}

/// Serves one streamed reply, waiting `pause` before each event.
fn serve(events: &'static [&'static str], pause: Duration) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        let mut stream = loop {
            let (mut stream, _) = listener.accept().unwrap();
            let (first, _) = read_request(&stream);
            if first.starts_with("POST") {
                break stream;
            }
            // The question about the chat template.
            let _ = write!(stream, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
        };
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n")
            .unwrap();
        for event in events {
            thread::sleep(pause);
            let data = format!("data: {event}\n\n");
            if write!(stream, "{:x}\r\n{data}\r\n", data.len()).is_err() {
                return;
            }
        }
        let _ = write!(stream, "0\r\n\r\n");
    });
    url
}

fn ask(url: &str, cancel: &Cancel, on_piece: &mut dyn FnMut(Piece)) -> Result<kern_llm::Turn, Error> {
    let messages = [Message::user("oi")];
    HttpBackend::new(url).chat(
        &Request { messages: &messages, tools: &[], max_tokens: 64, thinking: Thinking::Off, must_act: false },
        cancel,
        on_piece,
    )
}

#[test]
fn assembles_text_tool_calls_and_usage() {
    let url = serve(
        &[
            r#"{"choices":[{"delta":{"content":"Vou "},"finish_reason":null}]}"#,
            r#"{"choices":[{"delta":{"content":"ler."},"finish_reason":null}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"a1","function":{"name":"read_file","arguments":"{\"pa"}}]},"finish_reason":null}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"th\":\"x.py\"}"}}]},"finish_reason":null}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
            r#"{"choices":[],"usage":{"prompt_tokens":12,"completion_tokens":7}}"#,
            "[DONE]",
        ],
        Duration::ZERO,
    );
    let mut seen = Vec::new();
    let turn = ask(&url, &Cancel::default(), &mut |piece| seen.push(format!("{piece:?}"))).unwrap();
    assert_eq!(seen[..2], [r#"Text("Vou ")"#, r#"Text("ler.")"#]);
    assert_eq!(seen[3], r#"Call { index: 0, name: "read_file", arguments: "th\":\"x.py\"}" }"#);
    assert_eq!(turn.tool_calls[0].arguments.as_ref().unwrap()["path"], "x.py");
    assert_eq!((turn.usage.prompt, turn.usage.completion), (12, 7));
}

#[test]
fn text_arrives_while_the_reply_is_still_running() {
    let url = serve(
        &[
            r#"{"choices":[{"delta":{"content":"a"},"finish_reason":null}]}"#,
            r#"{"choices":[{"delta":{"content":"b"},"finish_reason":null}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
            "[DONE]",
        ],
        Duration::from_millis(300),
    );
    let started = Instant::now();
    let mut first = None;
    ask(&url, &Cancel::default(), &mut |_| {
        first.get_or_insert(started.elapsed());
    })
    .unwrap();
    assert!(first.unwrap() + Duration::from_millis(400) < started.elapsed());
}

#[test]
fn a_dropped_connection_is_an_error_and_not_a_short_answer() {
    let url = serve(&[r#"{"choices":[{"delta":{"content":"meta"},"finish_reason":null}]}"#], Duration::ZERO);
    assert!(matches!(ask(&url, &Cancel::default(), &mut |_| {}), Err(Error::Broken(_))));
}

#[test]
fn stopping_does_not_wait_for_the_first_token() {
    let url = serve(&["[DONE]"], Duration::from_secs(20));
    let cancel = Cancel::default();
    let stop = cancel.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(200));
        stop.cancel();
    });
    let started = Instant::now();
    assert!(matches!(ask(&url, &cancel, &mut |_| {}), Err(Error::Cancelled)));
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn a_missing_server_is_reported_as_unreachable() {
    let address = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    assert!(matches!(ask(&format!("http://{address}"), &Cancel::default(), &mut |_| {}), Err(Error::Unreachable(_))));
}

#[test]
fn a_connection_closed_between_requests_loses_nothing() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            thread::spawn(move || {
                read_request(&stream);
                let data = "data: {\"choices\":[{\"delta\":{\"content\":\"oi\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{data}", data.len()).unwrap();
                // Whatever comes next on this connection gets no answer.
                let _ = stream.read(&mut [0; 1]);
            });
        }
    });
    let backend = HttpBackend::new(&url);
    let messages = [Message::user("oi")];
    for _ in 0..2 {
        let request =
            Request { messages: &messages, tools: &[], max_tokens: 8, thinking: Thinking::Off, must_act: false };
        backend.chat(&request, &Cancel::default(), &mut |_| {}).unwrap();
        thread::sleep(Duration::from_millis(100));
    }
}

/// A server that is not `llama-server`: it has a list of models, asks for a key and thinks by itself.
fn other_server() -> (String, Receiver<(String, String)>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (sender, asked) = channel();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut head = String::new();
            while !head.ends_with("\r\n\r\n") {
                if reader.read_line(&mut head).unwrap() == 0 {
                    break;
                }
            }
            let head = head.to_lowercase();
            let size = head.split("content-length: ").nth(1).and_then(|rest| rest.lines().next()?.parse().ok());
            let mut body = vec![0; size.unwrap_or(0)];
            reader.read_exact(&mut body).unwrap();
            let (status, answer) = if !head.contains("authorization: bearer sk-1") {
                ("401 Unauthorized", r#"{"error":{"message":"no key"}}"#)
            } else if head.starts_with("get /v1/models") {
                ("200 OK", r#"{"data":[{"id":"small"},{"id":"nomic-embed-text"},{"id":"qwen4"}]}"#)
            } else if head.starts_with("get /api/version") {
                ("200 OK", r#"{"version":"0.40.5"}"#)
            } else if head.starts_with("get /api/ps") {
                ("200 OK", r#"{"models":[{"name":"qwen4","context_length":16384}]}"#)
            } else if head.starts_with("post") {
                let _ = sender.send((head, String::from_utf8(body).unwrap()));
                (
                    "200 OK",
                    concat!(
                        "data: {\"choices\":[{\"delta\":{\"reasoning\":\"hm\"}}]}\n\n",
                        "data: {\"choices\":[{\"delta\":{\"content\":\"oi\"},\"finish_reason\":\"stop\"}]}\n\n",
                        "data: [DONE]\n\n"
                    ),
                )
            } else {
                ("404 Not Found", "")
            };
            let size = answer.len();
            let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n{answer}");
        }
    });
    (url, asked)
}

#[test]
fn a_chosen_server_gets_the_key_and_the_name_of_the_model() {
    let (url, asked) = other_server();
    let at = |key: Option<&str>, model: Option<&str>| {
        HttpBackend::at(Endpoint { url: url.clone(), key: key.map(Into::into), model: model.map(Into::into) })
    };
    assert!(matches!(at(None, None).models(), Err(Error::Server { status: 401, .. })));
    assert_eq!(at(Some("sk-1"), None).models().unwrap(), ["small", "qwen4"]);
    let backend = at(Some("sk-1"), Some("qwen4"));
    assert!(backend.healthy());
    assert_eq!(backend.context_window(), Some(16384));
    let messages = [Message::user("oi")];
    let request = Request { messages: &messages, tools: &[], max_tokens: 64, thinking: Thinking::Off, must_act: false };
    let mut thought = String::new();
    let turn = backend.chat(&request, &Cancel::default(), &mut |piece| {
        if let Piece::Thought(text) = piece {
            thought += text;
        }
    });
    assert_eq!((turn.unwrap().content.as_str(), thought.as_str()), ("oi", "hm"));
    let (_, body) = asked.recv().unwrap();
    assert!(body.contains(r#""model": "qwen4""#) && body.contains(r#""reasoning_effort": "none""#), "{body}");
}

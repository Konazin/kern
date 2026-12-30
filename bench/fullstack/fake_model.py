"""Um servidor com o jeito do llama-server que só escreve os arquivos de uma pasta, um por resposta."""
from __future__ import annotations

import http.server
import json
import threading
import time
from pathlib import Path


class FakeModel:
    def __init__(self, fixture: Path, delay: float = 0):
        files = [p for p in sorted(fixture.rglob("*")) if p.is_file() and "__pycache__" not in p.parts]
        self.replies = [[("read_file", {"path": "nao-existe.py"})]]
        self.replies += [[("write_file", {"path": p.relative_to(fixture).as_posix(), "content": p.read_text()})] for p in files]
        self.replies += [[("list_files", {})]]
        self.next, self.lock = 0, threading.Lock()
        fake = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def answer(self, value, kind="application/json"):
                data = value if isinstance(value, bytes) else json.dumps(value).encode()
                self.send_response(200)
                self.send_header("Content-Type", kind)
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def do_GET(self):
                self.answer({"/props": {"default_generation_settings": {"n_ctx": 32768}, "model_path": "/modelos/Modelo-Simulado-7B.gguf"},
                             "/v1/models": {"data": [{"id": "Modelo-Simulado-7B"}]}, "/health": {"status": "ok"}}.get(self.path, {}))

            def do_POST(self):
                body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                if self.path != "/v1/chat/completions":
                    return self.answer({"prompt": "x", "tokens": [1] * 1000})
                if not body.get("stream"):
                    return self.answer({"choices": [{"message": {"role": "assistant", "content": "No"}, "finish_reason": "stop"}],
                                        "usage": {"prompt_tokens": 20, "completion_tokens": 1}})
                time.sleep(delay)
                with fake.lock:
                    calls = fake.replies[fake.next] if fake.next < len(fake.replies) else None
                    fake.next += 1
                text = "Sou o Modelo-Simulado-7B e a aplicação está pronta." if calls is None else ""
                delta = {"content": text} if calls is None else {"tool_calls": [
                    {"index": i, "id": f"c{fake.next}{i}", "type": "function", "function": {"name": name, "arguments": json.dumps(arguments)}}
                    for i, (name, arguments) in enumerate(calls)]}
                last = {"choices": [{"index": 0, "delta": {}, "finish_reason": "stop" if calls is None else "tool_calls"}],
                        "usage": {"prompt_tokens": 1000, "completion_tokens": 100},
                        "timings": {"prompt_n": 200, "prompt_ms": 400, "predicted_n": 100, "predicted_ms": 1000, "draft_n": 50, "draft_n_accepted": 40}}
                events = [{"choices": [{"index": 0, "delta": delta, "finish_reason": None}]}, last]
                self.answer(b"".join(b"data: " + json.dumps(event).encode() + b"\n\n" for event in events) + b"data: [DONE]\n\n", "text/event-stream")

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.server.daemon_threads = True
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}"

    def __enter__(self):
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        return self

    def __exit__(self, *_):
        self.server.shutdown()
        self.server.server_close()

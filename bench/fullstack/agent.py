"""Roda o Kern numa pasta vazia, com limite de tempo, e anota tudo o que passa entre ele e o modelo.

Um intermediário fica entre o Kern e o llama-server: é dele que saem os traces e os tokens, então o Kern medido é
o mesmo que as pessoas usam, sem nenhuma mudança.
"""
from __future__ import annotations

import csv
import http.client
import http.server
import json
import os
import re
import signal
import subprocess
import sys
import threading
import time
import urllib.request
from pathlib import Path
from urllib.parse import urlsplit

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from duel import children_memory  # noqa: E402

PROJECT = "/tmp/projeto"
VENV = "/opt/bench-venv"
CHAT = "/v1/chat/completions"
SAMPLE_EVERY = 1.0
TIME_IS_UP = ("AVISO DE TEMPO: os {limit} minutos acabaram. Você tem no máximo {extra} minutos extras, com perda de pontos, e depois a "
              "execução é encerrada. Não comece nada novo: deixe o app iniciando sem erro com python app.py e termine agora com "
              "uma resposta curta.")


# ------------------------------------------------------------------------------------------- trace

def assemble(raw: bytes) -> dict:
    """Junta os pedaços de uma resposta. Serve também para a resposta cortada no meio."""
    text = raw.decode("utf-8", "replace")
    out = {"content": "", "reasoning": "", "tool_calls": [], "finish": None, "usage": None, "timings": None,
           "pieces": 0}
    if not text.lstrip().startswith("data:"):
        try:
            whole = json.loads(text)
        except ValueError:
            return {**out, "broken": True}
        choice = (whole.get("choices") or [{}])[0]
        message = choice.get("message") or {}
        return {**out, "content": message.get("content") or "", "reasoning": message.get("reasoning_content") or "",
                "tool_calls": [{"name": c["function"]["name"], "arguments": c["function"]["arguments"]}
                               for c in message.get("tool_calls") or []],
                "finish": choice.get("finish_reason"), "usage": whole.get("usage"), "timings": whole.get("timings")}
    calls: dict[int, dict] = {}
    for line in text.splitlines():
        if not line.startswith("data:") or line[5:].strip() == "[DONE]":
            continue
        try:
            event = json.loads(line[5:])
        except ValueError:
            continue
        out["usage"] = event.get("usage") or out["usage"]
        out["timings"] = event.get("timings") or out["timings"]
        for choice in event.get("choices") or []:
            delta = choice.get("delta") or {}
            out["pieces"] += bool(delta.get("content") or delta.get("reasoning_content") or delta.get("tool_calls"))
            out["content"] += delta.get("content") or ""
            out["reasoning"] += delta.get("reasoning_content") or ""
            out["finish"] = choice.get("finish_reason") or out["finish"]
            for call in delta.get("tool_calls") or []:
                mine = calls.setdefault(call.get("index", 0), {"name": "", "arguments": ""})
                function = call.get("function") or {}
                mine["name"] += function.get("name") or ""
                mine["arguments"] += function.get("arguments") or ""
    out["tool_calls"] = [calls[index] for index in sorted(calls)]
    return out


class Recorder:
    """O intermediário. Cada conversa com o modelo vira um arquivo em `folder`."""

    def __init__(self, url: str, folder: Path):
        self.folder, self.calls, self.lock = folder, [], threading.Lock()
        self.started = time.monotonic()
        self.notice, self.notice_from, self.notice_at, self.noticed = "", float("inf"), None, None
        folder.mkdir(parents=True, exist_ok=True)
        target = urlsplit(url)
        recorder = self

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.0"

            def log_message(self, *_):
                pass

            def do_GET(self):
                self.forward(None)

            def do_POST(self):
                self.forward(self.rfile.read(int(self.headers.get("Content-Length") or 0)))

            def forward(self, body):
                chat = self.path.endswith(CHAT) and body is not None
                body = recorder.warn(body) if chat else body
                call = recorder.open(body) if chat else None
                raw = bytearray()
                upstream = http.client.HTTPConnection(target.hostname, target.port, timeout=3600)
                try:
                    headers = {k: v for k, v in self.headers.items()
                               if k.lower() not in ("host", "connection", "accept-encoding", "content-length")}
                    upstream.request(self.command, target.path.rstrip("/") + self.path, body, headers)
                    answer = upstream.getresponse()
                    self.send_response(answer.status)
                    self.send_header("Content-Type", answer.getheader("Content-Type") or "application/json")
                    self.end_headers()
                    while piece := answer.read1(65536):
                        if call and "first" not in call:
                            call["first"] = recorder.now()
                        raw += piece
                        self.wfile.write(piece)
                        self.wfile.flush()
                    if call:
                        call["complete"] = True
                except (OSError, http.client.HTTPException) as error:
                    if call:
                        call["cut"] = type(error).__name__
                    self.close_connection = True
                finally:
                    # Fechar aqui faz o servidor parar de escrever quando o Kern é encerrado.
                    upstream.close()
                    if call:
                        recorder.close(call, bytes(raw))

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.server.daemon_threads = True
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def now(self) -> float:
        return round(time.monotonic() - self.started, 3)

    def warn(self, body: bytes) -> bytes:
        """Depois do limite, o aviso entra na conversa como mensagem da pessoa, e fica no mesmo lugar dali em diante."""
        if time.monotonic() < self.notice_from:
            return body
        try:
            request = json.loads(body)
        except ValueError:
            return body
        messages = request.get("messages")
        if not messages or request.get("max_tokens") == 1:
            return body
        with self.lock:
            if self.noticed is None:
                self.noticed = time.monotonic()
            # O Kern não guarda o aviso; se ele encurtar a conversa, o aviso volta para o fim.
            if self.notice_at is None or self.notice_at > len(messages):
                self.notice_at = len(messages)
            messages.insert(self.notice_at, {"role": "user", "content": self.notice})
        return json.dumps(request, ensure_ascii=False).encode()

    def open(self, body: bytes) -> dict:
        try:
            request = json.loads(body)
        except ValueError:
            request = {}
        with self.lock:
            call = {"number": len(self.calls) + 1, "start": self.now(), "request": request, "complete": False,
                    # O Kern às vezes faz ao modelo uma pergunta de sim ou não, com um token de resposta.
                    "kind": "question" if request.get("max_tokens") == 1 else "turn"}
            self.calls.append(call)
        return call

    def close(self, call: dict, raw: bytes) -> None:
        call["end"] = self.now()
        call["response"] = assemble(raw)
        name = f"{call['number']:04}"
        (self.folder / f"{name}.raw").write_bytes(raw)
        (self.folder / f"{name}.json").write_text(json.dumps(call, ensure_ascii=False, indent=1))

    def stop(self) -> list[dict]:
        self.server.shutdown()
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline and any("end" not in call for call in self.calls):
            time.sleep(0.05)
        self.server.server_close()
        return self.calls


def steps(calls: list[dict]) -> list[dict]:
    """Cada ferramenta que o modelo chamou, com o resultado que ele viu na conversa seguinte."""
    turns = [call for call in calls if call["kind"] == "turn"]
    found = []
    for index, turn in enumerate(turns):
        asked = turn.get("response", {}).get("tool_calls") or []
        results: list[str] = []
        if index + 1 < len(turns):
            messages = turns[index + 1]["request"].get("messages") or []
            last = max((i for i, m in enumerate(messages) if m.get("tool_calls")), default=len(messages))
            results = [m.get("content") or "" for m in messages[last + 1:] if m.get("role") == "tool"]
        for position, call in enumerate(asked):
            try:
                arguments = json.loads(call["arguments"] or "{}")
                valid = isinstance(arguments, dict)
            except ValueError:
                arguments, valid = call["arguments"], False
            result = results[position] if position < len(results) else None
            found.append({"turn": turn["number"], "tool": call["name"], "arguments": arguments, "valid": valid,
                          "result": result, "status": status(result)})
    return found


def status(result: str | None) -> str:
    if result is None:
        return "no_result"
    if result.startswith("The user did not approve"):
        return "denied"
    if result.startswith("Error:"):
        return "failed"
    code = re.search(r"exit code (-?\d+)", result[:200])
    return "command_failed" if code and code[1] != "0" else "ok"


def count_steps(found: list[dict], known: set[str]) -> dict:
    seen, written = set(), set()
    counts = dict(tool_calls=len(found), invalid_calls=0, failed_calls=0, denied_calls=0, failed_commands=0,
                  repeated_calls=0, point_edits=0, files_created=0, file_rewrites=0, by_tool={})
    for step in found:
        counts["by_tool"][step["tool"]] = counts["by_tool"].get(step["tool"], 0) + 1
        counts["invalid_calls"] += not step["valid"] or bool(known) and step["tool"] not in known
        counts["failed_calls"] += step["status"] == "failed"
        counts["denied_calls"] += step["status"] == "denied"
        counts["failed_commands"] += step["status"] == "command_failed"
        key = json.dumps([step["tool"], step["arguments"]], sort_keys=True, ensure_ascii=False)
        counts["repeated_calls"] += key in seen
        seen.add(key)
        if step["status"] == "ok" and step["valid"]:
            path = os.path.normpath(str(step["arguments"].get("path", "")))
            if step["tool"] == "edit_file":
                counts["point_edits"] += 1
            elif step["tool"] == "write_file":
                counts["file_rewrites" if path in written else "files_created"] += 1
                written.add(path)
    return counts


def count_tokens(calls: list[dict]) -> dict:
    """`input` conta a conversa inteira de cada pedido; `input_read` só o que o servidor teve de ler de novo."""
    total = dict(input=0, input_read=0, output=0, read_ms=0.0, write_ms=0.0, drafted=0, accepted=0)
    unknown = 0
    for call in calls:
        response = call.get("response") or {}
        usage, timings = response.get("usage") or {}, response.get("timings") or {}
        if not usage and not timings:
            unknown += 1
            continue
        total["input"] += usage.get("prompt_tokens") or timings.get("prompt_n", 0) + timings.get("cache_n", 0)
        total["output"] += usage.get("completion_tokens") or timings.get("predicted_n", 0)
        total["input_read"] += timings.get("prompt_n", 0)
        if call["kind"] == "turn":
            total["read_ms"] += timings.get("prompt_ms", 0)
            total["write_ms"] += timings.get("predicted_ms", 0)
            total["drafted"] += timings.get("draft_n", 0)
            total["accepted"] += timings.get("draft_n_accepted", 0)
    turns = [c["response"]["timings"] for c in calls if c["kind"] == "turn" and (c.get("response") or {}).get("timings")]
    speed = lambda n, ms: round(sum(t.get(n, 0) for t in turns) / (sum(t.get(ms, 0) for t in turns) / 1000), 2) \
        if sum(t.get(ms, 0) for t in turns) else None  # noqa: E731
    return {**{key: int(value) for key, value in total.items() if not key.endswith("_ms")},
            "read_tps": speed("prompt_n", "prompt_ms"), "write_tps": speed("predicted_n", "predicted_ms"),
            "draft_acceptance": round(total["accepted"] / total["drafted"], 3) if total["drafted"] else None,
            # Uma resposta cortada pelo tempo não chega a dizer quantos tokens teve.
            "calls_without_count": unknown,
            "pieces_without_count": sum((c.get("response") or {}).get("pieces", 0) for c in calls
                                        if not (c.get("response") or {}).get("usage")
                                        and not (c.get("response") or {}).get("timings"))}


# --------------------------------------------------------------------------------------- telemetria

def read_number(path: Path | None, scale: float = 1) -> float | None:
    try:
        return int(path.read_text()) / scale if path else None
    except (OSError, ValueError):
        return None


class Machine:
    """Os sensores que este PC tiver. O que faltar fica vazio, nunca zero."""

    def __init__(self, server_pid: int | None):
        self.server_pid = server_pid
        self.gpu = self.cpu = self.package = None
        cards = []
        for sensor in sorted(Path("/sys/class/hwmon").glob("hwmon*")):
            name = (sensor / "name").read_text().strip() if (sensor / "name").exists() else ""
            if name == "amdgpu":
                cards.append((read_number(sensor / "device/mem_info_vram_total") or 0, sensor))
            elif name in ("k10temp", "coretemp", "zenpower"):
                self.cpu = sensor / "temp1_input"
        cards.sort(key=lambda card: card[0])
        if cards:
            self.gpu = cards[-1][1]
        if len(cards) > 1:
            self.package = cards[0][1]  # num processador com vídeo, é o consumo do processador inteiro

    def sample(self) -> dict:
        gpu = self.gpu
        meminfo = dict(line.split(":") for line in Path("/proc/meminfo").read_text().splitlines())
        meminfo = {key: int(value.split()[0]) / 1024 for key, value in meminfo.items()}
        power = lambda sensor: sensor and (read_number(sensor / "power1_average", 1e6)  # noqa: E731
                                           or read_number(sensor / "power1_input", 1e6))
        row = {"gpu_edge_c": read_number(gpu and gpu / "temp1_input", 1000),
               "gpu_junction_c": read_number(gpu and gpu / "temp2_input", 1000),
               "gpu_memory_c": read_number(gpu and gpu / "temp3_input", 1000),
               "cpu_c": read_number(self.cpu, 1000), "gpu_w": power(gpu), "cpu_w": power(self.package),
               "gpu_busy": read_number(gpu and gpu / "device/gpu_busy_percent"),
               "vram_mb": read_number(gpu and gpu / "device/mem_info_vram_used", 2**20),
               "gtt_mb": read_number(gpu and gpu / "device/mem_info_gtt_used", 2**20),
               "available_mb": round(meminfo["MemAvailable"]),
               "swap_mb": round(meminfo["SwapTotal"] - meminfo["SwapFree"])}
        row.update(self.server_memory())
        return row

    def server_memory(self) -> dict:
        """A parte `mapped` é o arquivo do modelo na memória: o sistema a devolve se outro programa precisar."""
        names = {"RssAnon": "server_own_mb", "RssFile": "server_mapped_mb", "RssShmem": "server_shared_mb"}
        found = dict.fromkeys(names.values())
        try:
            for line in Path(f"/proc/{self.server_pid}/status").read_text().splitlines():
                key, _, value = line.partition(":")
                if key in names:
                    found[names[key]] = round(int(value.split()[0]) / 1024, 1)
        except OSError:
            pass
        return found


def listener(port: int) -> int | None:
    """O processo que atende nesta porta, quando é do mesmo usuário."""
    inodes = set()
    for table in ("/proc/net/tcp", "/proc/net/tcp6"):
        try:
            for line in Path(table).read_text().splitlines()[1:]:
                fields = line.split()
                if fields[3] == "0A" and int(fields[1].rsplit(":", 1)[1], 16) == port:
                    inodes.add(f"socket:[{fields[9]}]")
        except OSError:
            continue
    for folder in Path("/proc").glob("[0-9]*/fd"):
        try:
            if any(os.readlink(link) in inodes for link in folder.iterdir()):
                return int(folder.parent.name)
        except OSError:
            continue
    return None


def mean(values) -> float | None:
    values = [value for value in values if value is not None]
    return round(sum(values) / len(values), 1) if values else None


def peak(values) -> float | None:
    return max((value for value in values if value is not None), default=None)


def summarize(samples: list[dict], before: dict) -> dict:
    column = lambda name: [row.get(name) for row in samples]  # noqa: E731
    total = [None if row["server_own_mb"] is None else
             row["server_own_mb"] + (row["server_mapped_mb"] or 0) + (row["server_shared_mb"] or 0) for row in samples]
    vram, base = peak(column("vram_mb")), before.get("vram_mb")
    return {
        "samples": len(samples),
        "server_ram_peak_mb": peak(total), "server_ram_own_peak_mb": peak(column("server_own_mb")),
        "server_ram_mapped_peak_mb": peak(column("server_mapped_mb")),
        "agent_ram_peak_mb": peak(column("agent_mb")),
        "available_ram_min_mb": min((v for v in column("available_mb") if v is not None), default=None),
        "swap_peak_mb": peak(column("swap_mb")), "swap_before_mb": before.get("swap_mb"),
        "vram_peak_mb": vram, "vram_desktop_mb": base, "gtt_peak_mb": peak(column("gtt_mb")),
        **{f"{name}_{how.__name__}": how(column(name)) for name in
           ("gpu_edge_c", "gpu_junction_c", "gpu_memory_c", "cpu_c", "gpu_w", "cpu_w", "gpu_busy") for how in (mean, peak)},
    }


# -------------------------------------------------------------------------------------------- rodada

def sandbox(workspace: Path, home: Path, kern: Path, venv: Path) -> list[str]:
    """O modelo só enxerga a própria pasta: os testes, os outros resultados e o nome do modelo ficam de fora."""
    return ["bwrap", "--ro-bind", "/", "/", "--tmpfs", "/home", "--tmpfs", "/root", "--tmpfs", "/mnt", "--tmpfs", "/opt",
            "--tmpfs", "/run", "--tmpfs", "/tmp", "--dev", "/dev", "--proc", "/proc", "--unshare-pid",
            "--die-with-parent", "--ro-bind", str(venv), VENV, "--bind", str(home), "/tmp/home",
            "--ro-bind", str(kern), "/tmp/bin/kern", "--bind", str(workspace), PROJECT, "--chdir", PROJECT]


def environment() -> dict:
    return {"PATH": f"{VENV}/bin:/usr/local/bin:/usr/bin:/bin", "HOME": "/tmp/home", "LANG": "C.UTF-8",
            "PYTHONDONTWRITEBYTECODE": "1"}


def run_kern(url: str, task: str, folder: Path, kern: Path, venv: Path, *, limit: float, extra: float = 0, config: str = "",
             server_pid: int | None = None, max_temperature: float = 90, min_memory: float = 600,
             before: dict | None = None) -> dict:
    """Uma execução. `folder` recebe o projeto, os traces e as medidas; nada é apagado quando o tempo acaba.

    Aos `limit` segundos o modelo é avisado; `extra` segundos depois, a execução é encerrada.
    """
    workspace, home = folder / "workspace", folder / "home"
    workspace.mkdir(parents=True)
    if any(workspace.iterdir()):
        raise SystemExit("a pasta do projeto tinha de estar vazia")
    (home / ".config/kern").mkdir(parents=True)
    (home / ".config/kern/config.toml").write_text(config)
    machine = Machine(server_pid)
    before = before or machine.sample()
    recorder = Recorder(url, folder / "trace")
    command = sandbox(workspace, home, kern, venv) + [
        "/tmp/bin/kern", "-C", PROJECT, "--url", recorder.url, "run", "--json", "--write", "--commands", "auto", "-m", task]
    samples, reason, hot, low = [], None, 0, 0
    with (folder / "stdout.txt").open("wb") as output, (folder / "stderr.txt").open("wb") as errors:
        started = time.monotonic()
        if extra:
            recorder.notice = TIME_IS_UP.format(limit=f"{limit / 60:g}", extra=f"{extra / 60:g}")
            recorder.notice_from = started + limit
        process = subprocess.Popen(command, env=environment(), stdin=subprocess.DEVNULL, stdout=output, stderr=errors,
                                   start_new_session=True)
        try:
            while reason is None:
                left = started + limit + extra - time.monotonic()
                try:
                    process.wait(max(0.0, min(left, SAMPLE_EVERY)))
                    reason = "finished"
                    break
                except subprocess.TimeoutExpired:
                    if time.monotonic() - started >= limit + extra:
                        reason = "time_limit"
                        break
                row = {"second": round(time.monotonic() - started, 1), **machine.sample(),
                       "agent_mb": round(children_memory(process.pid) / 1024, 1)}
                samples.append(row)
                hot = hot + 1 if (row["gpu_junction_c"] or 0) >= max_temperature else 0
                low = low + 1 if row["available_mb"] < min_memory else 0
                if hot >= 5:
                    reason = "stopped_too_hot"
                elif low >= 10:
                    reason = "stopped_low_memory"
                elif server_pid and not Path(f"/proc/{server_pid}").exists():
                    reason = "server_closed"
        except KeyboardInterrupt:
            reason = "stopped_by_operator"
        finally:
            if process.poll() is None:
                os.killpg(process.pid, signal.SIGKILL)
            process.wait()
        seconds = time.monotonic() - started
    calls = recorder.stop()
    if samples:
        with (folder / "samples.csv").open("w", newline="") as file:
            writer = csv.DictWriter(file, samples[0].keys())
            writer.writeheader()
            writer.writerows(samples)
    try:
        report = json.loads((folder / "stdout.txt").read_text())
    except ValueError:
        report = None
    found = steps(calls)
    (folder / "steps.json").write_text(json.dumps(found, ensure_ascii=False, indent=1))
    tools = {tool["function"]["name"] for call in calls for tool in call["request"].get("tools") or []}
    progress = (folder / "stderr.txt").read_text(errors="replace").splitlines()
    end = reason
    if reason == "finished":
        end = "kern_" + ((report or {}).get("stop") or (report or {}).get("outcome") or f"exit_{process.returncode}")
    return {
        "seconds": round(min(seconds, limit + extra), 1), "limit": limit, "end": end,
        "overtime_s": round(max(0.0, min(seconds, limit + extra) - limit), 1),
        "noticed_s": recorder.noticed and round(recorder.noticed - started, 1), "exit_code": process.returncode,
        "interventions": (reason != "finished") + (recorder.noticed is not None),
        "llm_calls": sum(call["kind"] == "turn" for call in calls),
        "llm_questions": sum(call["kind"] == "question" for call in calls),
        "llm_calls_cut": sum(not call["complete"] for call in calls),
        "replies_at_token_limit": sum((c.get("response") or {}).get("finish") == "length" for c in calls
                                      if c["kind"] == "turn"),
        "tokens": count_tokens(calls), "tools": count_steps(found, tools),
        "context_shortened": sum(line.startswith("context shortened") for line in progress),
        "checks": [progress[i + 1].strip() for i, line in enumerate(progress[:-1])
                   if line.startswith("●") and "tests" in line and not line.startswith("● run_command")],
        "machine": summarize(samples, before), "kern_report": report and {k: v for k, v in report.items() if k != "answer"},
        "answer": report and report.get("answer"),
    }


def get(url: str, path: str):
    with urllib.request.urlopen(url.rstrip("/") + path, timeout=15) as response:
        return response.read().decode()


def describe_server(url: str) -> dict:
    """Tudo o que identifica o modelo. Vai só para o manifesto privado."""
    found = {}
    for path in ("/props", "/v1/models"):
        try:
            found[path] = json.loads(get(url, path))
        except (OSError, ValueError):
            found[path] = None
    if found["/props"]:
        found["/props"].pop("chat_template", None)
    pid = listener(urlsplit(url).port or 80)
    found["pid"] = pid
    found["command"] = Path(f"/proc/{pid}/cmdline").read_text().split("\0")[:-1] if pid else None
    return found


def warm_up(url: str) -> float:
    """Uma resposta curta fora do tempo medido, para o modelo já estar na memória quando a tarefa começar."""
    body = json.dumps({"messages": [{"role": "user", "content": "Responda só: ok"}], "max_tokens": 16}).encode()
    started = time.monotonic()
    request = urllib.request.Request(url.rstrip("/") + CHAT, body, {"Content-Type": "application/json"})
    with urllib.request.urlopen(request, timeout=900) as response:
        response.read()
    return round(time.monotonic() - started, 1)

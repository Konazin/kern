"""Uma rodada: o Kern, o modelo e uma cópia do projeto, com limite de tempo, snapshots e telemetria.

O intermediário, os sensores e a contagem de tokens e ferramentas são os do benchmark full-stack, importados sem mudança.
"""
from __future__ import annotations

import csv
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import threading
import time
from pathlib import Path

import place

sys.path[:0] = [str(place.HERE.parent / "fullstack"), str(place.HERE.parent)]
import agent  # noqa: E402
from duel import children_memory  # noqa: E402

CHECKPOINTS = (5, 10, 20, 30)   # minutos
TIME_IS_UP = ("AVISO DE TEMPO: os {limit} minutos acabaram. Você tem no máximo {extra} minutos extras, com perda de pontos, e depois a "
              "execução é encerrada. Não comece nada novo: deixe o projeto compilando e com os testes passando, e termine agora com uma resposta curta.")
# Sem ninguém para aprovar, o Kern só roda comandos de uma lista. Estes são os do Maven que compilam ou testam.
GOALS = ("compile", "test-compile", "test", "verify", "package", "clean compile", "clean test", "clean verify", "clean package")
MAVEN = [f"mvn {flags}{goal}" for goal in GOALS for flags in ("", "-q ", "-B ", "-o ", "-q -B ", "-B -q ", "-o -q ", "-q -o ")]


def prepare(workspace: Path) -> str:
    """A cópia idêntica do projeto inicial, com um commit, como quem acabou de clonar."""
    place.copy_project(place.PROJECT, workspace)
    who = {"GIT_AUTHOR_NAME": "Inventory", "GIT_AUTHOR_EMAIL": "inventory@example.com", "GIT_COMMITTER_NAME": "Inventory",
           "GIT_COMMITTER_EMAIL": "inventory@example.com", "GIT_AUTHOR_DATE": "2026-03-01T12:00:00Z", "GIT_COMMITTER_DATE": "2026-03-01T12:00:00Z",
           "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_SYSTEM": "/dev/null"}
    for command in (["init", "-q", "-b", "main"], ["add", "-A"], ["commit", "-q", "-m", "Inventory 1.3.0"]):
        subprocess.run(["git", *command], cwd=workspace, env={**os.environ, **who}, check=True)
    return place.fingerprint(workspace)


# ---------------------------------------------------------------------------------------------------- snapshots

def listing(folder: Path) -> dict[str, tuple[int, int]]:
    found = {}
    for root, folders, files in os.walk(folder):
        folders[:] = [name for name in folders if name not in place.BUILT]
        for name in files:
            path = Path(root, name)
            try:
                stat = path.lstat()
            except FileNotFoundError:
                continue
            found[str(path.relative_to(folder))] = (stat.st_size, stat.st_mtime_ns)
    return found


def snapshot(workspace: Path, target: Path) -> dict:
    """Copia o projeto sem parar ninguém. Se um arquivo mudou durante a cópia, tenta de novo; se continuar mudando, avisa."""
    started = time.monotonic()
    for attempt in range(1, 4):
        shutil.rmtree(target, ignore_errors=True)
        before, problem = listing(workspace), None
        try:
            place.copy_project(workspace, target)
        except (OSError, shutil.Error) as error:
            problem = f"{type(error).__name__}: {error}"[:300]
        if problem is None and before == listing(workspace):
            return {"status": "ok", "attempts": attempt, "copy_ms": round(1000 * (time.monotonic() - started)), "files": len(before),
                    "fingerprint": place.fingerprint(target)}
        time.sleep(0.2)
    return {"status": "inconsistent", "attempts": 3, "problem": problem or "o projeto mudou durante as três cópias"}


class Snapshots:
    """Fotografa a pasta nos minutos marcados, de fora da sandbox, numa linha própria de baixa prioridade."""

    def __init__(self, workspace: Path, folder: Path, minutes, recorder):
        self.workspace, self.folder, self.recorder = workspace, folder, recorder
        self.taken: dict[str, dict] = {}
        self.stop = threading.Event()
        self.started = time.monotonic()
        self.minutes = minutes
        self.thread = threading.Thread(target=self.watch, daemon=True)
        self.thread.start()

    def watch(self) -> None:
        try:
            os.setpriority(os.PRIO_PROCESS, threading.get_native_id(), 15)
        except OSError:
            pass
        for minute in self.minutes:
            if self.stop.wait(max(0.0, self.started + minute * 60 - time.monotonic())):
                return
            self.take(f"{minute:g}min")

    def take(self, name: str) -> None:
        second = round(time.monotonic() - self.started, 1)
        writing = any("end" not in call for call in self.recorder.calls)
        self.taken[name] = {"second": second, "model_was_writing": writing, "model_calls": len(self.recorder.calls),
                            **snapshot(self.workspace, self.folder / name)}

    def finish(self, end: str) -> dict:
        self.stop.set()
        self.thread.join(60)
        self.take("final")
        for minute in self.minutes:
            self.taken.setdefault(f"{minute:g}min", {"status": "not_reached", "problem": f"a execução terminou antes ({end})"})
        return self.taken


# ---------------------------------------------------------------------------------------------------- tempos

def build_events(home: Path) -> list[dict]:
    found = []
    for file in home.rglob(".build-times.jsonl"):
        for line in file.read_text(errors="replace").splitlines():
            try:
                found.append(json.loads(line))
            except ValueError:
                continue
    return sorted(found, key=lambda event: event["start_ms"])


def times(calls: list[dict], builds: list[dict], seconds: float) -> dict:
    """Onde o tempo foi. As ferramentas são o intervalo entre o fim de uma resposta e o pedido seguinte."""
    total = lambda key: round(sum(((call.get("response") or {}).get("timings") or {}).get(key, 0) for call in calls) / 1000, 1)  # noqa: E731
    waiting = sum(call.get("end", seconds) - call["start"] for call in calls)
    spent = lambda *goals: round(sum(event["ms"] for event in builds if any(goal in event["goal"] for goal in goals)) / 1000, 1)  # noqa: E731
    return {"inference_s": round(total("prompt_ms") + total("predicted_ms"), 1), "prefill_s": total("prompt_ms"), "generation_s": total("predicted_ms"),
            "model_wait_s": round(waiting, 1), "tools_wait_s": round(max(0.0, seconds - waiting), 1),
            "compile_s": spent("compiler-plugin", "resources-plugin"), "tests_s": spent("surefire-plugin:test"),
            "other_build_s": round(spent("") - spent("compiler-plugin", "resources-plugin", "surefire-plugin:test"), 1),
            "compilations": sum("compiler-plugin:compile" in event["goal"] for event in builds),
            "failed_compilations": sum("compiler-plugin" in event["goal"] and event["result"] == "failed" for event in builds),
            "test_runs": sum("surefire-plugin:test" in event["goal"] for event in builds),
            "failed_test_runs": sum("surefire-plugin:test" in event["goal"] and event["result"] == "failed" for event in builds)}


def verified(workspace: Path, builds: list[dict]) -> bool | None:
    """Depois da última mudança em `src` ou no `pom.xml`, os testes rodaram (de verdade) e passaram?"""
    files = [workspace / "pom.xml", *(path for path in (workspace / "src").rglob("*") if path.is_file())]
    changed = max((path.stat().st_mtime for path in files if path.exists()), default=0) * 1000
    runs = [event for event in builds if "surefire-plugin:test" in event["goal"] and event["start_ms"] >= changed]
    if not runs or runs[-1]["result"] != "ok":
        return False
    # Com -DskipTests o passo também termina bem, mas não escreve relatório.
    return any(report.stat().st_mtime * 1000 >= runs[-1]["start_ms"] for report in (workspace / "target/surefire-reports").glob("TEST-*.xml"))


def energy(samples: list[dict]) -> dict:
    """Soma placa e processador segundo a segundo. O que o PC não mede fica vazio."""
    joules = {"gpu_w": None, "cpu_w": None}
    for before, now in zip(samples, samples[1:]):
        for key in joules:
            if now.get(key) is not None:
                joules[key] = (joules[key] or 0) + now[key] * (now["second"] - before["second"])
    hours = {key: None if value is None else round(value / 3600, 2) for key, value in joules.items()}
    known = [value for value in hours.values() if value is not None]
    return {"energy_wh": round(sum(known), 2) if known else None, "energy_gpu_wh": hours["gpu_w"], "energy_cpu_wh": hours["cpu_w"]}


def changes(steps: list[dict]) -> dict:
    """Reescrever um arquivo que veio com o projeto não é criar um novo, como o contador do full-stack supõe."""
    existing = {str(path.relative_to(place.PROJECT)) for path in place.PROJECT.rglob("*") if path.is_file()}
    rewritten = [os.path.normpath(str(step["arguments"].get("path", ""))) for step in steps
                 if step["tool"] == "write_file" and step["status"] == "ok" and step["valid"]]
    return {"initial_files_rewritten": sum(name in existing for name in rewritten)}


def diff_size(workspace: Path) -> dict:
    """Linhas contra o projeto inicial, separando código, testes e migrations. Descreve, não pontua."""
    done = subprocess.run(["git", "diff", "--no-index", "--numstat", "--no-renames", str(place.PROJECT), str(workspace)], capture_output=True, text=True)
    table = {part: {"files": 0, "added": 0, "removed": 0} for part in ("main", "test", "migration", "other")}
    for line in done.stdout.splitlines():
        added, removed, name = line.split("\t", 2)
        if set(place.BUILT) & set(re.split(r"[/{} >=]+", name)):
            continue
        part = "migration" if "db/migration" in name else "main" if "src/main" in name else "test" if "src/test" in name else "other"
        table[part]["files"] += 1
        table[part]["added"] += int(added) if added.isdigit() else 0
        table[part]["removed"] += int(removed) if removed.isdigit() else 0
    return table


# ---------------------------------------------------------------------------------------------------- rodada

def run(url: str, task: str, folder: Path, kern: Path, envs: Path, *, limit: float, extra: float, config: str = "", server_pid: int | None = None,
        max_temperature: float = 90, min_memory: float = 600, before: dict | None = None, checkpoints=CHECKPOINTS) -> dict:
    """Aos `limit` segundos o modelo é avisado; `extra` segundos depois, a execução é encerrada. Nada é apagado."""
    workspace, scratch = folder / "workspace", folder / "tmp"
    initial = prepare(workspace)
    (scratch / "home/.config/kern").mkdir(parents=True)
    (scratch / "home/.config/kern/config.toml").write_text(config)
    machine = agent.Machine(server_pid)
    before = before or machine.sample()
    recorder = agent.Recorder(url, folder / "trace")
    command = place.sandbox(envs, scratch, "--ro-bind", str(kern.resolve()), f"{place.INSIDE}/bin/kern", "--bind", str(workspace.resolve()), place.WORK,
                            "--chdir", place.WORK, network=True)
    command += [f"{place.INSIDE}/bin/kern", "-C", place.WORK, "--url", recorder.url, "run", "--json", "--write", "--commands", "auto",
                *(part for allowed in MAVEN for part in ("--allow-command", allowed)), "-m", task]
    samples, reason, hot, low = [], None, 0, 0
    with (folder / "stdout.txt").open("wb") as output, (folder / "stderr.txt").open("wb") as errors:
        started, epoch = time.monotonic(), time.time()
        recorder.notice = TIME_IS_UP.format(limit=f"{limit / 60:g}", extra=f"{extra / 60:g}")
        recorder.notice_from = started + limit
        process = subprocess.Popen(command, env=place.environment(), stdin=subprocess.DEVNULL, stdout=output, stderr=errors, start_new_session=True)
        pictures = Snapshots(workspace, folder / "snapshots", checkpoints, recorder)
        try:
            while reason is None:
                left = started + limit + extra - time.monotonic()
                try:
                    process.wait(max(0.0, min(left, agent.SAMPLE_EVERY)))
                    reason = "finished"
                    break
                except subprocess.TimeoutExpired:
                    if time.monotonic() - started >= limit + extra:
                        reason = "time_limit"
                        break
                row = {"second": round(time.monotonic() - started, 1), **machine.sample(), "agent_mb": round(children_memory(process.pid) / 1024, 1)}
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
        seconds = min(time.monotonic() - started, limit + extra)
    calls = recorder.stop()
    try:
        report = json.loads((folder / "stdout.txt").read_text())
    except ValueError:
        report = None
    end = reason if reason != "finished" else "kern_" + ((report or {}).get("stop") or (report or {}).get("outcome") or f"exit_{process.returncode}")
    pictures = pictures.finish(end)
    if samples:
        with (folder / "samples.csv").open("w", newline="") as file:
            writer = csv.DictWriter(file, samples[0].keys())
            writer.writeheader()
            writer.writerows(samples)
    found = agent.steps(calls)
    (folder / "steps.json").write_text(json.dumps(found, ensure_ascii=False, indent=1))
    builds = build_events(scratch / "home")
    (folder / "builds.json").write_text(json.dumps(builds, ensure_ascii=False, indent=1))
    tools = {tool["function"]["name"] for call in calls for tool in call["request"].get("tools") or []}
    progress = (folder / "stderr.txt").read_text(errors="replace").splitlines()
    turns = [call for call in calls if call["kind"] == "turn"]
    return {
        "seconds": round(seconds, 1), "limit": limit, "extra": extra, "end": end, "overtime_s": round(max(0.0, seconds - limit), 1),
        "noticed_s": recorder.noticed and round(recorder.noticed - started, 1), "exit_code": process.returncode,
        # Aviso e encerramento por tempo são da regra; ajuda humana é outra coisa, e só o operador sabe dizer.
        "automatic_interventions": (reason not in ("finished", "stopped_by_operator")) + (recorder.noticed is not None),
        "human_interventions": int(reason == "stopped_by_operator"),
        "initial_fingerprint": initial, "delivered_fingerprint": pictures["final"].get("fingerprint"), "started_epoch": round(epoch, 1),
        "llm_calls": len(turns), "llm_questions": len(calls) - len(turns), "llm_calls_cut": sum(not call["complete"] for call in calls),
        "replies_at_token_limit": sum((call.get("response") or {}).get("finish") == "length" for call in turns),
        "tokens": agent.count_tokens(calls), "tools": {**agent.count_steps(found, tools), **changes(found)},
        "context_shortened": sum(line.startswith("context shortened") for line in progress),
        "times": times(calls, builds, seconds), "verified_last_change": verified(workspace, builds), "diff": diff_size(workspace),
        "checkpoints": pictures, "machine": agent.summarize(samples, before), **energy(samples),
        "kern_report": report and {key: value for key, value in report.items() if key != "answer"}, "answer": report and report.get("answer"),
    }

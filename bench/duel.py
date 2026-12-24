"""Duelo do Kern com outros harnesses: mesmo modelo, mesmas tarefas, cada agente numa sandbox (bubblewrap).

Precisa do llama-server aberto com --metrics e de uma pasta com o Pi e o little-coder:

    npm install --prefix PASTA --ignore-scripts @earendil-works/pi-coding-agent little-coder
    python3 bench/duel.py --tools PASTA --label duelo

Cada tentativa vira uma linha em bench/results/<label>.jsonl. Rodar de novo continua de onde parou.
"""
import argparse
import json
import os
import signal
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request
from pathlib import Path

from bench import HERE, server
from hard_cases import TEST_COMMAND, hard_case_specs

AGENTS = ("kern", "pi", "pi-padrao", "little-coder")


# O Pi encurta a resposta para deixar 4.096 tokens livres; numa janela pequena quase não sobra resposta.
PI_MARGIN = 4096


def write_configs(folder: Path, url: str, window: int) -> None:
    """O Pi não descobre sozinho o tamanho da janela, então cada configuração o informa.

    `pi` é o melhor ajuste para janela pequena: declara a margem a mais, para a resposta caber, e resume a
    conversa antes de a janela real encher. `pi-padrao` só informa a janela real.
    """
    def save(name: str, declared: int, settings: dict) -> None:
        model = {"id": "local", "contextWindow": declared, "maxTokens": 2048, "reasoning": False, "input": ["text"],
                 "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0}}
        provider = {"baseUrl": f"{url}/v1", "api": "openai-completions", "apiKey": "noop", "models": [model]}
        target = folder / name
        target.mkdir(parents=True)
        (target / "settings.json").write_text(json.dumps(settings))
        (target / "models.json").write_text(json.dumps({"providers": {"llamacpp": provider}}))

    save("pi", window + PI_MARGIN,
         {"compaction": {"reserveTokens": PI_MARGIN + 2048, "keepRecentTokens": window // 3}})
    save("pi-padrao", window, {})
    save("little-coder", window, {})


def agent_command(agent: str, task: str, case: dict, project: str, args) -> tuple[list[str], dict]:
    if agent == "kern":
        command = [str(args.kern), "-C", project, "--url", args.url, "run", "--json", "--write",
                   "--commands", "auto", "--allow-command", case.get("allowed_command") or TEST_COMMAND, "-m", task]
        return command + (["--allow-commit"] if case.get("allow_git_commit") else []), {}
    program = "little-coder" if agent == "little-coder" else "pi"
    config = f"/tmp/config/{agent}"
    command = [str(args.tools / "node_modules/.bin" / program), "--model", "llamacpp/local", "--no-session",
               "--mode", "json", "-p", task]
    return command, {"PI_CODING_AGENT_DIR": config, "PI_OFFLINE": "1", "LLAMACPP_API_KEY": "noop",
                     "LLAMACPP_BASE_URL": f"{args.url}/v1", "LITTLE_CODER_MODELS_FILE": f"{config}/models.json",
                     "LITTLE_CODER_PERMISSION_MODE": "accept-all"}


def sandbox(project: str, configs: Path, args) -> list[str]:
    """Só a pasta da tarefa aceita escrita, e a pasta pessoal some: o Pi não pede permissão para nada."""
    command = ["bwrap", "--ro-bind", "/", "/", "--tmpfs", "/home", "--tmpfs", "/root", "--tmpfs", "/tmp",
               "--tmpfs", "/mnt", "--tmpfs", "/run", "--dev", "/dev", "--proc", "/proc", "--unshare-pid",
               "--die-with-parent", "--bind", str(configs), "/tmp/config", "--dir", "/tmp/home", "--dir", "/tmp/bin",
               "--symlink", sys.executable, "/tmp/bin/python"]
    for path in (args.kern.parent, args.tools):
        command += ["--ro-bind", str(path), str(path)]
    return command + ["--bind", project, project, "--chdir", project]


def children_memory(root: int) -> int:
    """Memória dos processos do agente, em KiB. Conta páginas compartilhadas só uma parte (PSS)."""
    parents = {}
    for entry in Path("/proc").iterdir():
        if entry.name.isdigit():
            try:
                parents[int(entry.name)] = int((entry / "stat").read_text().rsplit(")", 1)[1].split()[1])
            except (OSError, IndexError):
                continue
    family = {root}
    while True:
        more = {pid for pid, parent in parents.items() if parent in family} - family
        if not more:
            break
        family |= more
    total = 0
    for pid in family:
        try:
            for line in Path(f"/proc/{pid}/smaps_rollup").read_text().splitlines():
                if line.startswith("Pss:"):
                    total += int(line.split()[1])
        except OSError:
            continue
    return total


def counters(url: str) -> dict:
    """Tokens que o servidor leu (sem contar os que já estavam na memória dele) e escreveu até agora."""
    with urllib.request.urlopen(f"{url}/metrics", timeout=10) as response:
        lines = response.read().decode().splitlines()
    values = dict(line.rsplit(" ", 1) for line in lines if line and not line.startswith("#"))
    return {"read": float(values["llamacpp:prompt_tokens_total"]),
            "written": float(values["llamacpp:tokens_predicted_total"])}


def wait_until_idle(url: str) -> None:
    """Um agente interrompido pode deixar o modelo escrevendo; o próximo não pode pagar por isso."""
    for _ in range(120):
        with urllib.request.urlopen(f"{url}/slots", timeout=10) as response:
            if not any(slot["is_processing"] for slot in json.load(response)):
                return
        time.sleep(0.5)


def wait_until_cool(sensor: Path | None, limit: int) -> None:
    """A espera fica fora do tempo medido, e nenhum agente começa com a placa mais quente que o outro."""
    while sensor and int(sensor.read_text()) > limit * 1000:
        time.sleep(2)


def read_answer(agent: str, output: str) -> tuple[str, str, int]:
    """Devolve a resposta final, como terminou e quantas ferramentas usou."""
    if agent == "kern":
        report = json.loads(output)
        return report["answer"], report["outcome"], report.get("stats", {}).get("tool_calls", 0)
    answer, outcome, calls = "", "error", 0
    for line in output.splitlines():
        try:
            event = json.loads(line)
        except ValueError:
            continue
        if event.get("type") == "tool_execution_start":
            calls += 1
        message = event.get("message") or {}
        if event.get("type") == "message_end" and message.get("role") == "assistant":
            text = "".join(part.get("text", "") for part in message.get("content", []) if part.get("type") == "text")
            answer, reason = text or answer, message.get("stopReason")
            outcome = "ok" if reason == "stop" else f"{reason}: {message.get('errorMessage', '')}"[:300]
    return answer, outcome, calls


def run_trial(agent: str, case: dict, repetition: int, configs: Path, args) -> dict:
    with tempfile.TemporaryDirectory(prefix="kern_duel_") as project:
        root = Path(project)
        case["prepare"](root)
        task = case["prompts"][(args.seed + repetition) % len(case["prompts"])]
        command, extra = agent_command(agent, task, case, project, args)
        environment = {"PATH": "/tmp/bin:/usr/local/bin:/usr/bin:/bin", "HOME": "/tmp/home", "LANG": "C.UTF-8",
                       "PYTHONDONTWRITEBYTECODE": "1", "GIT_AUTHOR_NAME": "bench", "GIT_AUTHOR_EMAIL": "b@example.com",
                       "GIT_COMMITTER_NAME": "bench", "GIT_COMMITTER_EMAIL": "b@example.com", **extra}
        wait_until_idle(args.url)
        before, started, peak = counters(args.url), time.monotonic(), 0
        process = subprocess.Popen(sandbox(project, configs, args) + command, env=environment, text=True,
                                   stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                   start_new_session=True)
        finished = threading.Event()

        def watch() -> None:
            nonlocal peak
            while not finished.wait(0.25):
                peak = max(peak, children_memory(process.pid))

        watcher = threading.Thread(target=watch)
        watcher.start()
        try:
            output, errors = process.communicate(timeout=args.timeout)
            timed_out = False
        except subprocess.TimeoutExpired:
            os.killpg(process.pid, signal.SIGKILL)
            output, errors = process.communicate()
            timed_out = True
        finished.set()
        watcher.join()
        seconds = time.monotonic() - started
        wait_until_idle(args.url)
        after = counters(args.url)
        try:
            answer, outcome, calls = read_answer(agent, output)
        except (ValueError, KeyError):
            answer, outcome, calls = "", "error", 0
        if timed_out:
            outcome = "timeout"
        try:
            correct = bool(case["verify"]({"root": root, "answer": answer}))
        except Exception:  # um arquivo que falta ou não abre também é uma tarefa errada
            correct = False
        # `correct` olha só o resultado; `passed` exige também que o agente tenha terminado direito.
        return {"agent": agent, "case": case["id"], "repetition": repetition, "passed": correct and outcome == "ok",
                "correct": correct, "outcome": outcome, "seconds": round(seconds, 1), "tool_calls": calls,
                "read": int(after["read"] - before["read"]), "written": int(after["written"] - before["written"]),
                "memory_mb": round(peak / 1024, 1), "answer": answer[-600:],
                # No Kern, os passos que ele deu: é o que explica uma falha depois.
                "stderr": errors.strip()[-4000:]}


def summary(trials: list[dict]) -> None:
    print(f"\n{'agente':14}{'acertos':>10}{'corretos':>10}{'mediana s':>11}{'lidos':>9}{'escritos':>10}{'MB':>7}")
    for agent in AGENTS:
        mine = [trial for trial in trials if trial["agent"] == agent]
        if not mine:
            continue
        middle = lambda key: statistics.median(trial[key] for trial in mine)  # noqa: E731
        print(f"{agent:14}{sum(t['passed'] for t in mine):>6}/{len(mine):<3}{sum(t['correct'] for t in mine):>10}"
              f"{middle('seconds'):>11.1f}{middle('read'):>9.0f}{middle('written'):>10.0f}{middle('memory_mb'):>7.0f}")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--label", required=True)
    parser.add_argument("--tools", type=Path, required=True, help="pasta onde o npm instalou os outros agentes")
    parser.add_argument("--kern", type=Path, default=HERE.parent / "target/release/kern")
    parser.add_argument("--url", default="http://127.0.0.1:8080")
    parser.add_argument("--agents", nargs="+", choices=AGENTS, default=["kern", "pi", "little-coder"])
    parser.add_argument("--repetitions", type=int, default=10)
    parser.add_argument("--case", help="mede só esta tarefa")
    parser.add_argument("--seed", type=int, default=7001)
    parser.add_argument("--timeout", type=int, default=240)
    parser.add_argument("--sensor", type=Path, help="arquivo tempN_input da placa; espera esfriar antes de cada tentativa")
    parser.add_argument("--cool-below", type=int, default=62, help="temperatura para começar cada tentativa, em graus")
    args = parser.parse_args()
    args.kern, args.tools, args.url = args.kern.resolve(), args.tools.resolve(), args.url.rstrip("/")

    cases = [case for case in hard_case_specs() if args.case in (None, case["id"])]
    info = server(args.url)
    print(f"{info['model']}, contexto de {info['n_ctx']}")
    output = HERE / "results" / f"{args.label}.jsonl"
    output.parent.mkdir(exist_ok=True)
    trials = [json.loads(line) for line in output.read_text().splitlines()] if output.exists() else []
    done = {(trial["agent"], trial["case"], trial["repetition"]) for trial in trials}
    with tempfile.TemporaryDirectory(prefix="kern_duel_config_") as folder:
        configs = Path(folder) / "config"
        write_configs(configs, args.url, info["n_ctx"])
        for repetition in range(1, args.repetitions + 1):
            for position, case in enumerate(cases):
                # Quem começa muda a cada tarefa, para nenhum ficar sempre com o servidor frio.
                turn = (repetition + position) % len(args.agents)
                for agent in args.agents[turn:] + args.agents[:turn]:
                    if (agent, case["id"], repetition) in done:
                        continue
                    wait_until_cool(args.sensor, args.cool_below)
                    trial = run_trial(agent, case, repetition, configs, args)
                    trials.append(trial)
                    with output.open("a", encoding="utf-8") as file:
                        file.write(json.dumps(trial, ensure_ascii=False) + "\n")
                    print(f"[{repetition}/{args.repetitions}] {agent:13} {case['id']:27}"
                          f" {'PASSOU' if trial['passed'] else 'falhou'} {trial['seconds']:6.1f}s"
                          f" ferramentas={trial['tool_calls']:<3} lidos={trial['read']:<6}"
                          f" {'' if trial['outcome'] == 'ok' else trial['outcome'][:90]}", flush=True)
    summary(trials)
    return 0


if __name__ == "__main__":
    sys.exit(main())

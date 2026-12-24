"""Mede o Kern nas tarefas difíceis, usando o llama-server que já estiver aberto.

    python3 bench/bench.py --label prompt-novo
    python3 bench/bench.py --label prompt-antigo --prompt bench/prompts/zerocoding.txt

Grava os resultados em bench/results/. `--check` confere só as tarefas, sem modelo.
"""
import argparse
import json
import statistics
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

from hard_cases import TEST_COMMAND, hard_case_specs

HERE = Path(__file__).resolve().parent


def run_case(case: dict, repetition: int, args) -> dict:
    with tempfile.TemporaryDirectory(prefix="kern_bench_") as folder:
        root = Path(folder)
        case["prepare"](root)
        # A mesma escolha de pedido do ZeroCoding, para as duas medidas serem comparáveis.
        task = case["prompts"][(args.seed + repetition) % len(case["prompts"])]
        command = [str(args.kern), "-C", folder, "--url", args.url, "run", "--json", "--quiet", "--write", "-m", task,
                   "--allow-command", case.get("allowed_command") or TEST_COMMAND]
        # Sem lista, nenhum arquivo pode mudar; um nome impossível mantém as ferramentas de escrita visíveis.
        for name in case.get("writable_paths") or ("<nenhum>",):
            command += ["--only", name]
        if case.get("allow_git_commit"):
            command.append("--allow-commit")
        if args.prompt:
            command += ["--prompt", str(args.prompt)]
        if args.no_verify:
            command.append("--no-verify")
        started = time.monotonic()
        try:
            done = subprocess.run(command, capture_output=True, text=True, encoding="utf-8", timeout=args.timeout)
            report = json.loads(done.stdout)
        except subprocess.TimeoutExpired:
            report = {"answer": "", "outcome": "timeout"}
        except ValueError:
            report = {"answer": "", "outcome": "error", "error": done.stderr.strip()[-400:]}
        seconds = time.monotonic() - started
        try:
            correct = bool(case["verify"]({"root": root, "answer": report["answer"]}))
        except Exception:  # um arquivo que falta ou não abre também é uma tarefa errada
            correct = False
        return {"case": case["id"], "repetition": repetition, "passed": correct and report["outcome"] == "ok",
                "seconds": round(seconds, 1), "report": report}


def check_cases() -> int:
    """Uma conferência que aceita tudo ou nada tornaria o benchmark inútil."""
    problems = 0
    for case in hard_case_specs():
        if case["reference"] is None:
            continue
        with tempfile.TemporaryDirectory() as folder:
            context = {"root": Path(folder), "answer": ""}
            case["prepare"](context["root"])
            before = case["verify"](context)
            case["reference"](context["root"])
            good = not before and case["verify"](context)
        print("ok " if good else "ERRO", case["id"])
        problems += not good
    return problems


def server(url: str) -> dict:
    with urllib.request.urlopen(url.rstrip("/").removesuffix("/v1") + "/props", timeout=5) as response:
        props = json.load(response)
    return {"model": props.get("model_alias") or props.get("model_path"), "build": props.get("build_info"),
            "n_ctx": props["default_generation_settings"]["n_ctx"]}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--label", help="nome desta medida")
    parser.add_argument("--kern", type=Path, default=HERE.parent / "target/release/kern")
    parser.add_argument("--url", default="http://127.0.0.1:8080")
    parser.add_argument("--prompt", type=Path, help="outro prompt de sistema")
    parser.add_argument("--no-verify", action="store_true", help="desliga os testes automáticos depois da edição")
    parser.add_argument("--repetitions", type=int, default=3)
    parser.add_argument("--case", help="mede só esta tarefa")
    parser.add_argument("--seed", type=int, default=7001)
    parser.add_argument("--timeout", type=int, default=600)
    parser.add_argument("--check", action="store_true", help="confere as tarefas, sem modelo")
    args = parser.parse_args()
    if args.check:
        return check_cases()
    if not args.label:
        parser.error("falta --label")
    cases = [case for case in hard_case_specs() if args.case in (None, case["id"])]
    if not cases:
        parser.error(f"não existe a tarefa {args.case}")

    info = server(args.url)
    print(f"{info['model']}, contexto de {info['n_ctx']}")
    trials = []
    for repetition in range(1, args.repetitions + 1):
        for case in cases:
            trial = run_case(case, repetition, args)
            trials.append(trial)
            stats = trial["report"].get("stats", {})
            print(f"[{repetition}/{args.repetitions}] {case['id']:28} {'PASSOU' if trial['passed'] else 'falhou'}"
                  f" {trial['seconds']:6.1f}s  ferramentas={stats.get('tool_calls', 0)}"
                  f"  {trial['report'].get('error', '')}", flush=True)

    passed = sum(trial["passed"] for trial in trials)
    result = {"label": args.label, "server": info, "verify": not args.no_verify,
              "prompt": args.prompt.name if args.prompt else "padrão", "passed": passed, "total": len(trials),
              "median_seconds": statistics.median(trial["seconds"] for trial in trials), "trials": trials}
    output = HERE / "results" / f"{args.label}.json"
    output.parent.mkdir(exist_ok=True)
    output.write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(f"{passed} de {len(trials)}, mediana de {result['median_seconds']}s por tarefa. Detalhes em {output}")
    return 0


if __name__ == "__main__":
    sys.exit(main())

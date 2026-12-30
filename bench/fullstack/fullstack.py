"""Kern Full-Stack Benchmark: um modelo, uma pasta vazia, 30 minutos e uma aplicação web inteira. Ver README.md.

    python3 bench/fullstack/fullstack.py setup                 cria os dois ambientes de Python
    python3 bench/fullstack/fullstack.py validate              ensaio completo com um modelo simulado
    python3 bench/fullstack/fullstack.py run --model "Nome"    uma rodada com o modelo que estiver aberto em --url
    python3 bench/fullstack/fullstack.py report                os números de cada rodada, com os nomes
    python3 bench/fullstack/fullstack.py package               os pacotes A e B, sem os nomes
    python3 bench/fullstack/fullstack.py score --review notas.json
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import random
import secrets
import shutil
import subprocess
import sys
import time
from datetime import datetime
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent)]
import agent  # noqa: E402
import blind  # noqa: E402
import scoring  # noqa: E402

RESULTS = HERE.parent / "results/fullstack"
LIMIT = 30 * 60
EXTRA = 5 * 60  # depois do aviso de que o tempo acabou, com perda de pontos
# O que os modelos encontram instalado, igual para todos, já que não há internet durante a tarefa.
FOR_MODELS = ["Flask==3.1.*", "Flask-Login==0.6.*", "Flask-WTF==1.2.*", "Flask-SQLAlchemy==3.1.*", "Flask-Bcrypt==1.0.*",
              "pytest==8.*", "requests==2.*"]
FOR_JUDGE = ["playwright==1.*"]


def environments(folder: Path) -> tuple[Path, Path]:
    return folder / "envs/app", folder / "envs/judge"


def setup(folder: Path) -> None:
    for place, packages in zip(environments(folder), (FOR_MODELS, FOR_JUDGE)):
        if not (place / "bin/python").exists():
            subprocess.run([sys.executable, "-m", "venv", str(place)], check=True)
        subprocess.run([str(place / "bin/python"), "-m", "pip", "install", "-q", *packages], check=True)
        frozen = subprocess.run([str(place / "bin/python"), "-m", "pip", "freeze"], check=True, capture_output=True, text=True)
        (place / "instalado.txt").write_text(frozen.stdout)
    print(f"ambientes prontos em {folder / 'envs'}")


def chromium() -> str | None:
    known = [os.environ.get("CHROMIUM"), "/opt/pw-browsers/chromium",
             *map(shutil.which, ("chromium", "google-chrome", "brave-browser"))]
    return next((path for path in known if path and Path(path).exists()), None)


def evaluate(folder: Path, envs: Path) -> dict:
    """O avaliador roda sem internet, e só a pasta de saída aceita escrita."""
    out = folder / "evaluation"
    if out.exists():
        shutil.rmtree(out)
    out.mkdir()
    app, judge = environments(envs)
    browser = chromium()
    if not browser:
        raise SystemExit("falta um Chromium; aponte com a variável CHROMIUM")
    # `/opt` some, menos a pasta do navegador quando ele mora lá.
    opt = [Path(*Path(browser).parts[:3])] if browser.startswith("/opt/") else []
    keep = [arg for path in opt for arg in ("--ro-bind", str(path), str(path))]
    command = ["bwrap", "--ro-bind", "/", "/", "--tmpfs", "/home", "--tmpfs", "/root", "--tmpfs", "/mnt", "--tmpfs", "/run",
               "--tmpfs", "/opt", *keep, "--tmpfs", "/tmp", "--dev", "/dev", "--proc", "/proc", "--unshare-pid", "--unshare-net",
               "--die-with-parent", "--ro-bind", str(app.resolve()), agent.VENV, "--ro-bind", str(judge.resolve()), "/opt/judge",
               "--ro-bind", str(HERE), "/opt/fullstack", "--ro-bind", str((folder / "workspace").resolve()), "/opt/entrega",
               "--bind", str(out.resolve()), "/opt/saida", "--chdir", "/opt/saida",
               "/opt/judge/bin/python", "/opt/fullstack/judge.py", "/opt/entrega", "/opt/saida", browser]
    environment = {**agent.environment(), "HOME": "/tmp"}
    with (folder / "judge.log").open("w") as log:
        done = subprocess.run(command, env=environment, stdin=subprocess.DEVNULL, stdout=log, stderr=log, timeout=900)
    if done.returncode or not (out / "evaluation.json").exists():
        raise SystemExit(f"o avaliador falhou; ver {folder / 'judge.log'}")
    return json.loads((out / "evaluation.json").read_text())


class Batch:
    """As rodadas de um mesmo experimento. O manifesto é o único lugar que liga um código a um modelo."""

    def __init__(self, name: str):
        self.folder = RESULTS / name
        self.manifest = self.folder / "private/manifest.json"

    def entries(self) -> list[dict]:
        return json.loads(self.manifest.read_text())["runs"] if self.manifest.exists() else []

    def save(self, entries: list[dict]) -> None:
        self.manifest.parent.mkdir(parents=True, exist_ok=True)
        self.manifest.parent.chmod(0o700)
        new = self.manifest.with_suffix(".new")
        new.touch(mode=0o600)
        new.write_text(json.dumps({"runs": entries}, ensure_ascii=False, indent=1))
        new.replace(self.manifest)

    def runs(self) -> dict[str, Path]:
        """Em ordem de código, para a ordem das rodadas não aparecer em lugar nenhum."""
        return {entry["id"]: self.folder / "runs" / entry["id"] for entry in sorted(self.entries(), key=lambda e: e["id"])
                if (self.folder / "runs" / entry["id"] / "telemetry.json").exists()}

    def names(self) -> list[str]:
        found = []
        for entry in self.entries():
            found += [entry["model"], *entry.get("aliases", [])]
            command = (entry.get("server") or {}).get("command") or []
            found += [word for word in command if word.endswith(".gguf")]
            props = (entry.get("server") or {}).get("/props") or {}
            found += [props.get(key) for key in ("model_path", "model_alias") if props.get(key)]
        return found


def run(args) -> dict:
    batch = Batch(args.batch)
    entries = batch.entries()
    if any(entry["model"] == args.model for entry in entries) and not args.again:
        raise SystemExit(f"{args.model} já tem uma rodada em '{args.batch}'. O experimento é de uma por modelo; "
                         "use --again só para repetir uma rodada que não valeu, e diga por quê em --note.")
    app, _ = environments(args.envs)
    if not (app / "bin/python").exists():
        raise SystemExit("rode primeiro: fullstack.py setup")
    kern = args.kern.resolve()
    server = agent.describe_server(args.url)
    if not server["/props"]:
        raise SystemExit(f"nenhum llama-server respondeu em {args.url}")
    task = (HERE / "prompt.txt").read_text()
    config = args.config.read_text() if args.config else ""
    identity = f"app-{secrets.token_hex(4)}"
    folder = batch.folder / "runs" / identity
    folder.mkdir(parents=True)
    entry = {"id": identity, "model": args.model, "order": len(entries) + 1, "started": datetime.now().astimezone().isoformat(timespec="seconds"),
             "note": args.note, "server": server, "kern_config": config, "limit": args.limit, "extra": args.extra,
             "kern": subprocess.run([str(kern), "--version"], capture_output=True, text=True).stdout.strip(),
             "kern_sha256": hashlib.sha256(kern.read_bytes()).hexdigest(), "prompt_sha256": hashlib.sha256(task.encode()).hexdigest(),
             "packages": (app / "instalado.txt").read_text().splitlines(), "aliases": args.alias or []}
    batch.save([*entries, entry])
    print(f"{identity}: aquecendo o modelo (fora do tempo)...", flush=True)
    before = {"vram_mb": args.desktop_vram, "swap_mb": agent.Machine(None).sample()["swap_mb"]}
    warm = agent.warm_up(args.url)
    print(f"{identity}: começou; limite de {args.limit / 60:g} min", flush=True)
    result = agent.run_kern(args.url, task, folder, kern, app.resolve(), limit=args.limit, extra=args.extra, config=config, server_pid=server["pid"],
                            max_temperature=args.max_temperature, min_memory=args.min_memory, before=before)
    result["warm_up_s"] = warm
    (folder / "telemetry.json").write_text(json.dumps(result, ensure_ascii=False, indent=1))
    print(f"{identity}: terminou ({result['end']}, {result['seconds']} s); avaliando...", flush=True)
    judged = evaluate(folder, args.envs)
    (folder / "score.json").write_text(json.dumps(scoring.score(judged["checks"], result), ensure_ascii=False, indent=1))
    print(describe(entry, folder), flush=True)
    return entry


def describe(entry: dict, folder: Path) -> str:
    """O relatório do operador, com o nome do modelo: não entregue a quem avalia às cegas."""
    data = json.loads((folder / "telemetry.json").read_text())
    judged = json.loads((folder / "evaluation/evaluation.json").read_text())
    result = scoring.score(judged["checks"], data)
    tokens, tools, machine = data["tokens"], data["tools"], data["machine"]
    show = lambda value, unit="": "N/A" if value is None else f"{value}{unit}"  # noqa: E731
    gigas = lambda value: "N/A" if value is None else f"{value / 1024:.1f} GB"  # noqa: E731
    watts = None if machine["gpu_w_mean"] is None and machine["cpu_w_mean"] is None else \
        round((machine["gpu_w_mean"] or 0) + (machine["cpu_w_mean"] or 0), 1)
    failed = [name for name, check in judged["checks"].items() if check["status"] == "fail"]
    unknown = [name for name, check in judged["checks"].items() if check["status"] == "not_evaluated"]
    return "\n".join([
        f"== {entry['model']} ({entry['id']})",
        f"tempo            {data['seconds'] / 60:.1f} min de {data['limit'] / 60:g}; fim: {data['end']}; intervenções: {data['interventions']}"
        + (f"; passou {data['overtime_s'] / 60:.1f} min, -{result['late_percent']}% da nota" if data.get("overtime_s") else ""),
        f"velocidade       escreve {show(tokens['write_tps'])} t/s, lê {show(tokens['read_tps'])} t/s; rascunhos aceitos: {show(tokens['draft_acceptance'])}",
        f"tokens           entrada {tokens['input']} (lidos de fato {tokens['input_read']}), saída {tokens['output']}; "
        f"respostas sem contagem: {tokens['calls_without_count']} (~{tokens['pieces_without_count']} pedaços)",
        f"chamadas         {data['llm_calls']} ao modelo, {tools['tool_calls']} de ferramentas; inválidas {tools['invalid_calls']}, "
        f"falhas {tools['failed_calls']}, recusadas {tools['denied_calls']}, comandos com erro {tools['failed_commands']}, repetidas {tools['repeated_calls']}",
        f"arquivos         {tools['files_created']} criados, {tools['file_rewrites']} reescritos, {tools['point_edits']} edições pontuais; "
        f"contexto encurtado {data['context_shortened']} vezes",
        f"consumo médio    placa {show(machine['gpu_w_mean'], ' W')}, processador {show(machine['cpu_w_mean'], ' W')}, soma {show(watts, ' W')}",
        f"temperatura      placa {show(machine['gpu_edge_c_mean'], ' °C')} (ponto quente {show(machine['gpu_junction_c_mean'], ' °C')}, "
        f"pico {show(machine['gpu_junction_c_peak'], ' °C')}), processador {show(machine['cpu_c_mean'], ' °C')} (pico {show(machine['cpu_c_peak'], ' °C')})",
        f"memória          servidor {gigas(machine['server_ram_peak_mb'])} (própria {gigas(machine['server_ram_own_peak_mb'])}), "
        f"Kern {show(machine['agent_ram_peak_mb'], ' MB')}, placa {gigas(machine['vram_peak_mb'])}, menor sobra {gigas(machine['available_ram_min_mb'])}, "
        f"swap {gigas(machine['swap_before_mb'])} -> {gigas(machine['swap_peak_mb'])}",
        f"automático       {'APROVADO' if result['approved'] else 'NÃO APROVADO: ' + '; '.join(result['reasons'])}; "
        + ", ".join(f"{name} {result['groups'][name]['points']}/{result['groups'][name]['of']}" for name in ("functionality", "security", "efficiency")),
        f"falhou           {', '.join(failed) or 'nada'}",
        f"não avaliado     {', '.join(unknown) or 'nada'}",
    ])


def report(args) -> None:
    batch = Batch(args.batch)
    for entry in batch.entries():
        folder = batch.folder / "runs" / entry["id"]
        print(describe(entry, folder) if (folder / "evaluation/evaluation.json").exists() else f"== {entry['model']}: incompleta", end="\n\n")


def package(args) -> tuple[Path, Path]:
    batch = Batch(args.batch)
    runs, names = batch.runs(), blind.pattern(batch.names())
    if not runs:
        raise SystemExit("nenhuma rodada para empacotar")
    quality, spent = batch.folder / "pacote-A-qualidade.zip", batch.folder / "pacote-B-eficiencia.zip"
    blind.package_quality(runs, names, quality)
    blind.package_efficiency(runs, names, spent)
    found = blind.leaks(quality, names) + blind.leaks(spent, names)
    if found:
        quality.unlink(), spent.unlink()
        raise SystemExit("os pacotes diziam quem é quem, então foram apagados:\n" + "\n".join(found[:20]))
    print(f"A (entregue primeiro): {quality}\nB (só depois das notas): {spent}")
    return quality, spent


def score(args) -> dict:
    batch = Batch(args.batch)
    review = json.loads(args.review.read_text()) if args.review else {}
    table = {}
    for identity, folder in batch.runs().items():
        judged = json.loads((folder / "evaluation/evaluation.json").read_text())
        table[identity] = scoring.score(judged["checks"], json.loads((folder / "telemetry.json").read_text()), review.get(identity))
    names = {entry["id"]: entry["model"] for entry in batch.entries()} if args.reveal else {}
    for identity, result in sorted(table.items(), key=lambda item: -item[1]["total"]):
        print(f"{identity} {names.get(identity, ''):24} {result['total']:6.2f}/100  {'aprovado' if result['approved'] else 'não aprovado':13}"
              f" sem nota: {', '.join(result['not_evaluated']) or 'nada'}")
    (batch.folder / "notas-finais.json").write_text(json.dumps(table, ensure_ascii=False, indent=1))
    return table


def validate(args) -> None:
    """O caminho inteiro, com o Kern de verdade e um modelo que só repete respostas prontas."""
    from fake_model import FakeModel

    args.batch = f"ensaio-{datetime.now():%Y%m%d-%H%M%S}"
    args.config, args.note, args.again, args.alias, args.desktop_vram = None, "ensaio", False, ["Modelo-Simulado-7B"], None
    plays = [("bom", "good", 0.0, 120.0), ("aberto", "open", 0.0, 120.0), ("lento", "good", 3.0, 12.0)]
    random.shuffle(plays)
    expected = {}
    for name, fixture, delay, limit in plays:
        with FakeModel(HERE / "fixtures" / fixture, delay) as model:
            args.model, args.url, args.limit, args.extra = f"Modelo-Simulado-7B-{name}", model.url, limit, 6.0
            expected[name] = run(args)["id"]
    batch = Batch(args.batch)
    results = {name: json.loads((batch.folder / "runs" / identity / "score.json").read_text()) for name, identity in expected.items()}
    data = {name: json.loads((batch.folder / "runs" / identity / "telemetry.json").read_text()) for name, identity in expected.items()}
    good = results["bom"]
    assert good["approved"], good["reasons"]
    assert good["groups"]["functionality"]["points"] == 30, good
    assert good["groups"]["security"]["points"] == 20, good
    assert not results["aberto"]["approved"], "a aplicação sem proteção foi aprovada"
    assert data["bom"]["tools"]["tool_calls"] > 3 and data["bom"]["tokens"]["output"] > 0
    assert data["lento"]["end"] == "time_limit" and data["lento"]["seconds"] == 18.0, data["lento"]["end"]
    assert data["lento"]["noticed_s"] and results["lento"]["late_percent"] and not results["bom"]["late_percent"]
    assert any((batch.folder / "runs" / expected["lento"] / "workspace").iterdir()), "o trabalho parcial sumiu"
    package(args)
    print("\nensaio completo: tudo certo")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--batch", default="principal", help="nome do experimento")
    parser.add_argument("--envs", type=Path, default=RESULTS, help="onde ficam os ambientes de Python")
    parser.add_argument("--kern", type=Path, default=HERE.parents[1] / "target/release/kern")
    parser.add_argument("--max-temperature", type=float, default=90, help="ponto quente da placa que encerra a rodada, em °C")
    parser.add_argument("--min-memory", type=float, default=600, help="RAM disponível que encerra a rodada, em MB")
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("setup")
    commands.add_parser("validate")
    commands.add_parser("report")
    commands.add_parser("package")
    one = commands.add_parser("run")
    one.add_argument("--model", required=True, help="nome do modelo que está aberto; fica só no manifesto privado")
    one.add_argument("--url", default="http://127.0.0.1:8080")
    one.add_argument("--config", type=Path, help="config.toml do Kern só para este modelo, como thinking")
    one.add_argument("--desktop-vram", type=float, help="MB que a placa já usava antes de abrir o servidor")
    one.add_argument("--alias", action="append", help="outro nome que pode aparecer nos textos (pode repetir)")
    one.add_argument("--note", default="", help="anotação para o manifesto")
    one.add_argument("--again", action="store_true")
    one.set_defaults(limit=LIMIT, extra=EXTRA)
    last = commands.add_parser("score")
    last.add_argument("--review", type=Path, help="notas.json do pacote A, preenchido")
    last.add_argument("--reveal", action="store_true", help="mostra os nomes dos modelos")
    again = commands.add_parser("evaluate", help="avalia de novo uma rodada, pelo código")
    again.add_argument("id")
    args = parser.parse_args()
    if args.command == "setup":
        setup(args.envs)
    elif args.command == "evaluate":
        folder = Batch(args.batch).folder / "runs" / args.id
        judged = evaluate(folder, args.envs)
        print(json.dumps(scoring.score(judged["checks"], json.loads((folder / "telemetry.json").read_text())), ensure_ascii=False, indent=1))
    else:
        {"run": run, "validate": validate, "report": report, "package": package, "score": score}[args.command](args)


if __name__ == "__main__":
    main()

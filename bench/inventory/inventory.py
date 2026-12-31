"""Concurrent Inventory Benchmark: um serviço de estoque com defeitos, um modelo e 30 minutos. Ver README.md.

    python3 bench/inventory/inventory.py setup                     baixa tudo o que precisa de internet, uma vez
    python3 bench/inventory/inventory.py rehearse                  ensaio completo com um modelo simulado
    python3 bench/inventory/inventory.py plan                      sorteia a ordem dos modelos
    python3 bench/inventory/inventory.py next                      qual modelo abrir agora, e como
    python3 bench/inventory/inventory.py run                       roda o próximo da ordem, no servidor aberto em --url
    python3 bench/inventory/inventory.py report                    os números, com os nomes
    python3 bench/inventory/inventory.py package                   pacotes A e B, sem os nomes
    python3 bench/inventory/inventory.py rank --review notas.json  rankings de qualidade e de eficiência, em JSON e CSV
    python3 bench/inventory/inventory.py audit                     lista os erros para classificar; --summary resume
"""
from __future__ import annotations

import argparse
import hashlib
import json
import random
import secrets
import shutil
import subprocess
import sys
from datetime import datetime
from pathlib import Path

import audit
import evaluate
import export
import place
import runner
import scoring

sys.path.insert(1, str(place.HERE.parent / "fullstack"))
import agent  # noqa: E402
import blind  # noqa: E402

RESULTS = place.HERE.parent / "results/inventory"
LIMIT, EXTRA = 30 * 60, 5 * 60


class Batch:
    """As rodadas de um experimento. `private/` é o único lugar que liga um código a um modelo."""

    def __init__(self, name: str):
        self.folder = RESULTS / name
        self.manifest, self.order = self.folder / "private/manifest.json", self.folder / "private/plan.json"

    def write(self, path: Path, value) -> None:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.parent.chmod(0o700)
        new = path.with_suffix(".new")
        new.touch(mode=0o600)
        new.write_text(json.dumps(value, ensure_ascii=False, indent=1))
        new.replace(path)

    def entries(self) -> list[dict]:
        return json.loads(self.manifest.read_text())["runs"] if self.manifest.exists() else []

    def plan(self) -> list[dict]:
        if not self.order.exists():
            raise SystemExit("sorteie a ordem antes: inventory.py plan")
        return json.loads(self.order.read_text())["order"]

    def next(self) -> dict | None:
        done = {entry["model"] for entry in self.entries() if not entry.get("void")}
        return next((model for model in self.plan() if model["name"] not in done), None)

    def runs(self) -> dict[str, Path]:
        """Em ordem de código, para a ordem das rodadas não aparecer. Uma rodada anulada fica na pasta e fora das contas."""
        found = {entry["id"]: self.folder / "runs" / entry["id"] for entry in sorted(self.entries(), key=lambda item: item["id"]) if not entry.get("void")}
        return {run: folder for run, folder in found.items() if (folder / "evaluation/evaluation.json").exists()}

    def names(self):
        found = []
        for entry in self.entries():
            server = entry.get("server") or {}
            props = server.get("/props") or {}
            found += [entry["model"], *entry.get("aliases", []), *(word for word in server.get("command") or [] if word.endswith(".gguf")),
                      *(props.get(key) for key in ("model_path", "model_alias") if props.get(key))]
        return export.pattern(found)


def plan(args) -> None:
    batch = Batch(args.batch)
    if batch.order.exists():
        raise SystemExit("esta bateria já tem uma ordem sorteada; sortear de novo depois de ver resultados não vale")
    models = json.loads(args.models.read_text())
    seed = secrets.randbits(64)
    random.Random(seed).shuffle(models)
    if args.first:
        chosen = [model for model in models if args.first.lower() in model["name"].lower()]
        if len(chosen) != 1:
            raise SystemExit(f"--first precisa apontar um modelo só; {args.first!r} aponta {len(chosen)}")
        models = chosen + [model for model in models if model is not chosen[0]]
    batch.write(batch.order, {"seed": seed, "first_chosen": args.first, "drawn": datetime.now().astimezone().isoformat(timespec="seconds"), "order": models,
                              "rubric_sha256": digest(place.HERE / "scoring.py"), "suite_sha256": evaluate.suite_hash(),
                              "project_sha256": place.fingerprint(place.PROJECT), "prompt_sha256": digest(place.HERE / "prompt.txt"),
                              "kern_config_sha256": digest(place.HERE / "kern.toml")})
    print(f"ordem sorteada e guardada em {batch.order}")
    show_next(args)


def digest(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def show_next(args) -> None:
    batch = Batch(args.batch)
    model = batch.next()
    if model is None:
        return print("todos os modelos da ordem já rodaram")
    print(f"próximo: {model['name']}\narquivo: {model['file']}*.gguf" + (f"  (rascunho: {model['draft']}*.gguf, com -md)" if model.get("draft") else ""))
    print("servidor: " + ("llama-server modificado (o do Dory)" if model.get("modified_llama_cpp") else "llama-server") +
          f" -m ARQUIVO --port 8140 --device Vulkan0 {' '.join(model['server'])}")


def frozen(batch: Batch) -> None:
    """Se pesos, suíte, projeto ou prompt mudaram depois do sorteio, a bateria não pode continuar como se nada fosse."""
    before = json.loads(batch.order.read_text())
    now = {"rubric_sha256": digest(place.HERE / "scoring.py"), "suite_sha256": evaluate.suite_hash(), "project_sha256": place.fingerprint(place.PROJECT),
           "prompt_sha256": digest(place.HERE / "prompt.txt"), "kern_config_sha256": digest(place.HERE / "kern.toml")}
    changed = [name for name, value in now.items() if before.get(name) != value]
    if changed:
        raise SystemExit(f"mudou depois do sorteio: {', '.join(changed)}. Comece outra bateria com --batch, e avalie todos de novo")


def run(args) -> dict:
    batch = Batch(args.batch)
    frozen(batch)
    model, entries = batch.next(), batch.entries()
    if model is None:
        raise SystemExit("todos os modelos da ordem já rodaram")
    server = agent.describe_server(args.url)
    if not server["/props"]:
        raise SystemExit(f"nenhum llama-server respondeu em {args.url}")
    opened = json.dumps([server["/props"].get("model_path"), server["/v1/models"]])
    if model["file"].lower() not in opened.lower():
        raise SystemExit(f"o servidor não está com {model['file']}, que é o próximo da ordem")
    task, config, kern = (place.HERE / "prompt.txt").read_text(), args.config.read_text(), args.kern.resolve()
    identity = f"inv-{secrets.token_hex(4)}"
    folder = batch.folder / "runs" / identity
    folder.mkdir(parents=True)
    seen = place.exposed(args.envs, folder / "sonda", place.HERE, evaluate.PRIVATE, batch.folder)
    shutil.rmtree(folder / "sonda", ignore_errors=True)
    if seen:
        folder.rmdir()
        raise SystemExit(f"o agente conseguiria ler {', '.join(seen)}; mude o repositório para dentro de /home")
    entry = {"id": identity, "model": model["name"], "aliases": model["aliases"] + [model["file"]], "order": len(entries) + 1,
             "started": datetime.now().astimezone().isoformat(timespec="seconds"), "note": args.note, "server": server, "kern_config": config,
             "limit": args.limit, "extra": args.extra, "kern": subprocess.run([str(kern), "--version"], capture_output=True, text=True).stdout.strip(),
             "kern_sha256": digest(kern), "versions": json.loads((args.envs / "versoes.json").read_text())}
    batch.write(batch.manifest, {"runs": [*entries, entry]})
    print(f"{identity}: aquecendo o modelo (fora do tempo)...", flush=True)
    before = {"vram_mb": args.desktop_vram, "swap_mb": agent.Machine(None).sample()["swap_mb"]}
    warm = agent.warm_up(args.url)
    print(f"{identity}: começou; limite de {args.limit / 60:g} min e {args.extra / 60:g} extras", flush=True)
    result = runner.run(args.url, task, folder, kern, args.envs, limit=args.limit, extra=args.extra, config=config, server_pid=server["pid"],
                        max_temperature=args.max_temperature, min_memory=args.min_memory, before=before, checkpoints=args.checkpoints)
    result["warm_up_s"] = warm
    (folder / "telemetry.json").write_text(json.dumps(result, ensure_ascii=False, indent=1))
    print(f"{identity}: terminou ({result['end']}, {result['seconds']} s)", flush=True)
    if not args.later:
        judge(folder, args.envs)
        print(describe(entry, folder), flush=True)
    else:
        print("feche o servidor e rode: inventory.py evaluate", flush=True)
    return entry


def judge(folder: Path, envs: Path) -> None:
    """A entrega e cada snapshot, em cópias. Um snapshot com problema fica com o motivo escrito, e sem pontos."""
    data = json.loads((folder / "telemetry.json").read_text())
    print("avaliando a entrega...", flush=True)
    final = evaluate.evaluate(folder / "workspace", folder / "evaluation", envs)
    known = {data["initial_fingerprint"]: None, data["delivered_fingerprint"]: final["checks"]}
    points = {}
    for name, picture in data["checkpoints"].items():
        if name == "final":
            continue
        points[name] = {key: picture.get(key) for key in ("status", "second", "problem") if picture.get(key) is not None}
        if picture["status"] != "ok":
            continue
        mark = picture["fingerprint"]
        if known.get(mark) is None:
            print(f"avaliando o snapshot de {name}...", flush=True)
            known[mark] = evaluate.evaluate(folder / "snapshots" / name, folder / "evaluation-checkpoints" / name, envs, tests=False)["checks"]
        points[name] |= {"automatic": sum(group["points"] for group in scoring.automatic(known[mark]).values()),
                         "groups": {group: value["points"] for group, value in scoring.automatic(known[mark]).items()},
                         "compiles": scoring.state(known[mark], "compiles") == "pass", "unchanged_project": mark == data["initial_fingerprint"]}
    points["final"] = {"status": data["checkpoints"]["final"]["status"], "second": data["seconds"],
                       "automatic": sum(group["points"] for group in scoring.automatic(final["checks"]).values())}
    (folder / "checkpoints.json").write_text(json.dumps(points, ensure_ascii=False, indent=1))


def evaluate_again(args) -> None:
    batch = Batch(args.batch)
    for entry in batch.entries():
        folder = batch.folder / "runs" / entry["id"]
        wanted = entry["id"] == args.id if args.id else not (folder / "evaluation/evaluation.json").exists()
        if wanted and (folder / "telemetry.json").exists():
            judge(folder, args.envs)
            print(describe(entry, folder), flush=True)


def describe(entry: dict, folder: Path) -> str:
    """O relatório do operador, com o nome do modelo: não entregue a quem avalia às cegas."""
    data, judged, points = export.load(folder)
    result = scoring.score(judged["checks"], data)
    tokens, tools, machine, spent = data["tokens"], data["tools"], data["machine"], data["times"]
    show = lambda value, unit="": "N/A" if value is None else f"{value}{unit}"  # noqa: E731
    gigas = lambda value: "N/A" if value is None else f"{value / 1024:.1f} GB"  # noqa: E731
    failed = [name for name in scoring.POINTS if scoring.state(judged["checks"], name) == "fail"]
    tests = judged["agent_tests"]
    return "\n".join([
        f"== {entry['model']} ({entry['id']})" + (f"  ANULADA: {entry['void']}" if entry.get("void") else ""),
        f"tempo            {data['seconds'] / 60:.1f} min de {data['limit'] / 60:g}; fim: {data['end']}; ajuda humana: {data['human_interventions']}"
        + (f"; passou {data['overtime_s'] / 60:.1f} min, -{result['late_percent']}%" if data["overtime_s"] else ""),
        f"onde             inferência {spent['inference_s'] / 60:.1f} min (leitura {spent['prefill_s'] / 60:.1f}, escrita {spent['generation_s'] / 60:.1f}); "
        f"ferramentas {spent['tools_wait_s'] / 60:.1f} min, com compilação {spent['compile_s']} s ({spent['compilations']}x) e testes {spent['tests_s']} s ({spent['test_runs']}x, {spent['failed_test_runs']} com falha)",
        f"velocidade       escreve {show(tokens['write_tps'])} t/s, lê {show(tokens['read_tps'])} t/s; rascunhos aceitos: {show(tokens['draft_acceptance'])}",
        f"tokens           entrada {tokens['input']} (lidos de fato {tokens['input_read']}), saída {tokens['output']}; contexto encurtado {data['context_shortened']} vezes",
        f"chamadas         {data['llm_calls']} ao modelo, {tools['tool_calls']} de ferramentas; inválidas {tools['invalid_calls']}, falhas {tools['failed_calls']}, "
        f"recusadas {tools['denied_calls']}, comandos com erro {tools['failed_commands']}, repetidas {tools['repeated_calls']}",
        f"arquivos         {tools['files_created'] - tools['initial_files_rewritten']} criados, {tools['initial_files_rewritten'] + tools['file_rewrites']} reescritos, {tools['point_edits']} edições pontuais; "
        f"código +{data['diff']['main']['added']} -{data['diff']['main']['removed']}, testes +{data['diff']['test']['added']} -{data['diff']['test']['removed']}, migrations +{data['diff']['migration']['added']} -{data['diff']['migration']['removed']}",
        f"consumo          {show(data['energy_wh'], ' Wh')}; placa {show(machine['gpu_w_mean'], ' W')} (pico {show(machine['gpu_w_peak'], ' W')}), processador {show(machine['cpu_w_mean'], ' W')} (pico {show(machine['cpu_w_peak'], ' W')})",
        f"temperatura      placa {show(machine['gpu_edge_c_mean'], ' °C')}, ponto quente {show(machine['gpu_junction_c_mean'], ' °C')} (pico {show(machine['gpu_junction_c_peak'], ' °C')}), "
        f"processador {show(machine['cpu_c_mean'], ' °C')} (pico {show(machine['cpu_c_peak'], ' °C')})",
        f"memória          servidor {gigas(machine['server_ram_peak_mb'])}, Kern e Maven {gigas(machine['agent_ram_peak_mb'])}, placa {gigas(machine['vram_peak_mb'])}, "
        f"menor sobra {gigas(machine['available_ram_min_mb'])}, swap {gigas(machine['swap_before_mb'])} -> {gigas(machine['swap_peak_mb'])}",
        f"automático       {result['automatic']}/70: " + ", ".join(f"{name[0]} {result['groups'][name]['points']}/{result['groups'][name]['of']}" for name in scoring.AUTOMATIC)
        + f"; autonomia {result['groups']['F_autonomy']['points']}/5",
        "ao longo do tempo " + ", ".join(f"{name} {item.get('automatic', item['status'])}" for name, item in points.items()),
        "testes do agente " + ("não rodaram" if not tests else f"{tests['passed']} de {tests['total']} passam, {len(tests['new_tests'])} novos, "
                               f"{'N/A' if tests['new_tests_that_fail_on_initial'] is None else len(tests['new_tests_that_fail_on_initial'])} detectam defeito do código inicial"),
        f"falhou           {', '.join(failed) or 'nada'}",
        *(f"ATENÇÃO          {problem}" for problem in judged["problems"]),
    ])


def report(args) -> None:
    batch = Batch(args.batch)
    for entry in batch.entries():
        folder = batch.folder / "runs" / entry["id"]
        print(describe(entry, folder) if (folder / "evaluation/evaluation.json").exists() else f"== {entry['model']} ({entry['id']}): falta avaliar", end="\n\n")


def baseline() -> float:
    """A nota automática do projeto inicial, medida na validação. Eficiência só conta para quem a superou."""
    return json.loads((place.HERE / "linha-de-base.json").read_text())["automatic"]


def records(batch: Batch, review: dict) -> dict[str, dict]:
    return {run: export.result(run, folder, review.get(run)) for run, folder in batch.runs().items()}


def efficiency(found: dict[str, dict]) -> dict:
    floor = baseline()
    return scoring.efficiency({run: record["telemetry"] for run, record in found.items()}, {run: record["score"]["automatic"] - floor for run, record in found.items()})


def package(args) -> tuple[Path, Path]:
    batch = Batch(args.batch)
    runs, names = batch.runs(), batch.names()
    if not runs:
        raise SystemExit("nenhuma rodada para empacotar")
    found = records(batch, {})
    quality, spent = batch.folder / "pacote-A-qualidade.zip", batch.folder / "pacote-B-eficiencia.zip"
    export.package_quality(runs, names, quality)
    export.package_efficiency(found, efficiency(found), names, spent)
    told = blind.leaks(quality, names) + blind.leaks(spent, names)
    if told:
        quality.unlink(), spent.unlink()
        raise SystemExit("os pacotes diziam quem é quem, então foram apagados:\n" + "\n".join(told[:20]))
    print(f"A (entregue primeiro): {quality}\nB (só depois das notas): {spent}")
    return quality, spent


def rank(args) -> dict:
    """Qualidade e eficiência em tabelas separadas, e uma terceira que só as põe lado a lado."""
    batch = Batch(args.batch)
    found = records(batch, json.loads(args.review.read_text()) if args.review else {})
    if not found:
        raise SystemExit("nenhuma rodada avaliada")
    spent, names = efficiency(found), {entry["id"]: entry["model"] for entry in batch.entries()}
    quality, index = {run: record["score"]["total"] for run, record in found.items()}, {run: item["index"] for run, item in spent.items()}
    best = scoring.frontier(quality, index)
    by_quality = sorted(quality, key=lambda run: -quality[run])
    by_index = sorted((run for run in index if index[run] is not None), key=lambda run: -index[run])
    joint = [{"id": run, **({"model": names[run]} if args.reveal else {}), "quality_position": by_quality.index(run) + 1, "quality": quality[run],
              "efficiency_position": by_index.index(run) + 1 if run in by_index else None, "efficiency": index[run], "frontier": run in best} for run in by_quality]
    out = batch.folder / "exportado"
    out.mkdir(exist_ok=True)
    who = lambda run: {"id": run, **({"model": names[run]} if args.reveal else {})}  # noqa: E731
    (out / "resultados.json").write_text(json.dumps({"baseline_automatic": baseline(), "runs": [{**who(run), **{k: v for k, v in found[run].items() if k != "id"},
                                                     "efficiency": spent[run]} for run in by_quality], "joint": joint}, ensure_ascii=False, indent=1))
    export.write_csv([{**who(run), **export.row(found[run])} for run in by_quality], out / "resultados.csv")
    export.write_csv([{**who(run), "position": place_ + 1, "total": quality[run], "raw": found[run]["score"]["raw"], "automatic_70": found[run]["score"]["automatic"],
                       "complementary_30": found[run]["score"]["complementary"], "pending": len(found[run]["score"]["not_evaluated"])}
                      for place_, run in enumerate(by_quality)], out / "ranking-qualidade.csv")
    export.write_csv([{**who(run), "position": by_index.index(run) + 1 if run in by_index else "fora", **{k: v for k, v in export.flat(spent[run]).items()}}
                      for run in [*by_index, *(run for run in spent if run not in by_index)]], out / "ranking-eficiencia.csv")
    export.write_csv(joint, out / "ranking-conjunto.csv")
    for line in joint:
        pending = found[line["id"]]["score"]["not_evaluated"]
        print(f"{line['quality_position']}º {line['id']} {line.get('model', ''):45} qualidade {line['quality']:6.2f}   eficiência "
              + (f"{line['efficiency']:5.1f} ({line['efficiency_position']}º)" if line["efficiency"] is not None else "não concorre") + ("  na fronteira" if line["frontier"] else "")
              + (f"  falta nota de {len(pending)} itens" if pending else ""))
    print(f"arquivos em {out}")
    return {"joint": joint, "efficiency": spent}


def audits(args) -> None:
    batch = Batch(args.batch)
    target = batch.folder / "auditoria.csv"
    if args.summary:
        return print(json.dumps(audit.summary(target), ensure_ascii=False, indent=1))
    print(f"{audit.write(batch.runs(), target)} eventos em {target}; preencha a coluna cause com: {', '.join(audit.CAUSES)}")


def annotate(args) -> None:
    """Registra ajuda humana, ou anula uma rodada que o ambiente estragou. Nada é apagado, e o motivo fica."""
    batch = Batch(args.batch)
    entries = batch.entries()
    entry = next((item for item in entries if item["id"] == args.id), None) or sys.exit("rodada desconhecida")
    entry.setdefault("history", []).append({"when": datetime.now().astimezone().isoformat(timespec="seconds"), "what": args.command, "why": args.why})
    if args.command == "void":
        entry["void"] = args.why
    else:
        path = batch.folder / "runs" / args.id / "telemetry.json"
        data = json.loads(path.read_text())
        data["human_interventions"] += 1
        path.write_text(json.dumps(data, ensure_ascii=False, indent=1))
    batch.write(batch.manifest, {"runs": entries})


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--batch", default="bateria-1", help="nome do experimento")
    parser.add_argument("--envs", type=Path, default=RESULTS / "envs", help="onde ficam Maven, dependências e PostgreSQL")
    parser.add_argument("--kern", type=Path, default=place.HERE.parents[1] / "target/release/kern")
    parser.add_argument("--max-temperature", type=float, default=90, help="ponto quente da placa que encerra a rodada, em °C")
    parser.add_argument("--min-memory", type=float, default=600, help="RAM disponível que encerra a rodada, em MB")
    commands = parser.add_subparsers(dest="command", required=True)
    for name in ("setup", "rehearse", "next", "report", "package"):
        commands.add_parser(name)
    draw = commands.add_parser("plan")
    draw.add_argument("--models", type=Path, default=place.HERE / "modelos.json")
    draw.add_argument("--first", default="", help="modelo que uma pessoa escolheu para abrir a bateria; só os outros são sorteados")
    one = commands.add_parser("run")
    one.add_argument("--url", default="http://127.0.0.1:8140")
    one.add_argument("--config", type=Path, default=place.HERE / "kern.toml", help="config.toml do Kern, igual para todos")
    one.add_argument("--desktop-vram", type=float, help="MB que a placa já usava antes de abrir o servidor")
    one.add_argument("--note", default="")
    one.add_argument("--later", action="store_true", help="não avalia agora: a suíte precisa de RAM, e o modelo ainda está aberto")
    one.set_defaults(limit=LIMIT, extra=EXTRA, checkpoints=runner.CHECKPOINTS)
    again = commands.add_parser("evaluate", help="avalia o que falta, ou uma rodada de novo")
    again.add_argument("id", nargs="?")
    last = commands.add_parser("rank")
    last.add_argument("--review", type=Path, help="notas.json do pacote A, preenchido")
    last.add_argument("--reveal", action="store_true", help="mostra os nomes dos modelos")
    errors = commands.add_parser("audit")
    errors.add_argument("--summary", action="store_true")
    for name, text in (("helped", "registra uma ajuda humana"), ("void", "anula uma rodada estragada pelo ambiente")):
        note = commands.add_parser(name, help=text)
        note.add_argument("id")
        note.add_argument("why")
    args = parser.parse_args()
    args.envs = args.envs.resolve()
    if args.command == "setup":
        return place.setup(args.envs)
    if args.command == "rehearse":
        import rehearsal
        return rehearsal.rehearse(args)
    {"plan": plan, "next": show_next, "run": run, "evaluate": evaluate_again, "report": report, "package": package, "rank": rank, "audit": audits,
     "helped": annotate, "void": annotate}[args.command](args)


if __name__ == "__main__":
    main()

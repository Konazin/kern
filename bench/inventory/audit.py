"""A lista de tudo o que deu errado numa rodada, com a prova, para uma pessoa dizer de quem foi a culpa. Nada é atribuído sozinho."""
from __future__ import annotations

import csv
import json
from collections import Counter
from pathlib import Path

CAUSES = {"modelo": "falha do modelo", "harness": "falha do Kern", "engine": "falha do llama-server", "ambiente": "falha do PC, do Maven ou da sandbox",
          "interacao": "interação entre componentes", "inconclusiva": "causa inconclusiva"}
FIELDS = ["id", "run", "kind", "where", "evidence", "detail", "cause", "note"]


def events(run: str, folder: Path) -> list[dict]:
    data = json.loads((folder / "telemetry.json").read_text())
    found = []

    def add(kind, where, evidence, detail):
        found.append({"id": f"{run}-{len(found) + 1:03}", "run": run, "kind": kind, "where": where, "evidence": evidence,
                      "detail": " ".join(str(detail).split())[:400], "cause": "", "note": ""})
    if data["end"] != "kern_finished":
        add("fim", f"{data['seconds']:g} s", "telemetry.json", data["end"])
    seen = Counter()
    for number, step in enumerate(json.loads((folder / "steps.json").read_text()), 1):
        key = json.dumps([step["tool"], step["arguments"]], sort_keys=True)
        seen[key] += 1
        kind = {"failed": "ferramenta falhou", "denied": "comando recusado", "command_failed": "comando com erro", "no_result": "sem resultado"}.get(step["status"])
        if not step["valid"]:
            kind = "chamada inválida"
        elif kind is None and seen[key] >= 3:
            kind = "repetição"
        if kind:
            add(kind, f"passo {number}", f"trace/{step['turn']:04}.json", f"{step['tool']} {json.dumps(step['arguments'], ensure_ascii=False)[:150]} -> {(step['result'] or '')[:220]}")
    for trace in sorted((folder / "trace").glob("*.json")):
        call = json.loads(trace.read_text())
        response = call.get("response") or {}
        if not call["complete"] or response.get("broken"):
            add("resposta cortada", f"chamada {call['number']}", f"trace/{trace.name}", call.get("cut") or "a resposta não chegou inteira")
        elif response.get("finish") == "length":
            add("limite de tokens", f"chamada {call['number']}", f"trace/{trace.name}", "a resposta parou no limite de tamanho")
    evaluation = folder / "evaluation/evaluation.json"
    if evaluation.exists():
        for name, check in json.loads(evaluation.read_text())["checks"].items():
            if check["status"] != "pass":
                add(f"critério {check['status']}", name, "evaluation/evaluation.json", check.get("detail", ""))
    return found


def write(runs: dict[str, Path], target: Path) -> int:
    """Uma auditoria já começada não se perde: o que foi classificado continua."""
    old = {(row["run"], row["kind"], row["where"], row["detail"]): row for row in read(target)} if target.exists() else {}
    rows = [event for run, folder in runs.items() for event in events(run, folder)]
    for row in rows:
        kept = old.get((row["run"], row["kind"], row["where"], row["detail"]))
        if kept:
            row.update(cause=kept["cause"], note=kept["note"])
    with target.open("w", newline="") as file:
        writer = csv.DictWriter(file, FIELDS)
        writer.writeheader()
        writer.writerows(rows)
    return len(rows)


def read(target: Path) -> list[dict]:
    with target.open(newline="") as file:
        return list(csv.DictReader(file))


def summary(target: Path) -> dict:
    rows = read(target)
    wrong = sorted({row["cause"] for row in rows if row["cause"] and row["cause"] not in CAUSES})
    if wrong:
        raise SystemExit(f"causas desconhecidas: {wrong}; use {', '.join(CAUSES)}")
    return {run: {"por causa": dict(Counter(row["cause"] or "sem classificar" for row in rows if row["run"] == run)),
                  "por tipo": dict(Counter(row["kind"] for row in rows if row["run"] == run))} for run in sorted({row["run"] for row in rows})}

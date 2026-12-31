"""Exportações: tudo com nomes para quem opera, e os pacotes anônimos para quem avalia às cegas."""
from __future__ import annotations

import csv
import json
import re
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path

import place
import scoring

sys.path.insert(1, str(place.HERE.parent / "fullstack"))
import blind  # noqa: E402

# O mesmo limpador do full-stack, com os tipos de arquivo deste projeto.
TEXT = blind.TEXT | {".java", ".xml", ".properties", ".sql", ".yml", ".yaml", ".kt", ".gitignore", ".config"}


def pattern(names: list[str]):
    """O do full-stack, sem as palavras que o próprio projeto usa: `Cascade` é nome de modelo e também anotação do JPA."""
    own = [path for path in place.PROJECT.rglob("*") if path.is_file() and not set(place.BUILT) & set(path.relative_to(place.PROJECT).parts)]
    common = {word.lower() for path in [*own, place.HERE / "RUBRICA.md"] for word in re.findall(r"[A-Za-z0-9.]+", path.read_text())}
    names = [Path(name).name for name in names if name]
    whole = [re.escape(name) for name in sorted(set(names), key=len, reverse=True) if name.lower() not in common]
    distinctive = [" ".join(word for word in re.split(r"[^A-Za-z0-9.]+", name) if word.lower() not in common) for name in names]
    return re.compile("|".join([*whole, blind.pattern([name for name in distinctive if name.strip()]).pattern]), re.I)


def code(text: str, names) -> str:
    """No código saem só os nomes e as pastas pessoais: uma data ali é dado de teste, e não a hora da rodada."""
    return re.sub(r"/home/[\w.-]+", "/home/pessoa", names.sub(blind.HIDDEN, text))


def load(folder: Path) -> tuple[dict, dict, dict]:
    read = lambda name: json.loads((folder / name).read_text())  # noqa: E731
    return read("telemetry.json"), read("evaluation/evaluation.json"), read("checkpoints.json") if (folder / "checkpoints.json").exists() else {}


def flat(value, prefix: str = "") -> dict:
    if isinstance(value, dict):
        return {key: item for name, inner in value.items() for key, item in flat(inner, f"{prefix}{name}.").items()}
    return {prefix[:-1]: value}


def result(run: str, folder: Path, review: dict | None) -> dict:
    """O registro completo de uma rodada, sem o nome do modelo."""
    data, judged, points = load(folder)
    data = {key: value for key, value in data.items() if key not in ("answer", "kern_report", "started_epoch")}
    return {"id": run, "score": scoring.score(judged["checks"], data, review), "checks": judged["checks"], "agent_tests": judged["agent_tests"],
            "evaluation_problems": judged["problems"], "suite_sha256": judged["suite_sha256"], "checkpoint_scores": points, "telemetry": data}


def row(record: dict) -> dict:
    """Uma linha por rodada, com ponto decimal e vírgula separando."""
    score, data = record["score"], record["telemetry"]
    line = {"id": record["id"], "total": score["total"], "raw": score["raw"], "late_percent": score["late_percent"], "automatic_70": score["automatic"],
            "complementary_30": score["complementary"], "pending": " ".join(score["not_evaluated"])}
    line |= {group: value["points"] for group, value in score["groups"].items()}
    line |= {f"checkpoint_{name}": item.get("automatic", item["status"]) for name, item in record["checkpoint_scores"].items()}
    line |= flat({key: value for key, value in data.items() if key not in ("checkpoints", "tools")})
    line |= {f"tools.{key}": value for key, value in data["tools"].items() if key != "by_tool"}
    line |= {f"check.{name}": scoring.state(record["checks"], name) for name in scoring.POINTS}
    return line


def write_csv(rows: list[dict], target: Path) -> None:
    fields = list(dict.fromkeys(key for line in rows for key in line))
    with target.open("w", newline="") as file:
        writer = csv.DictWriter(file, fields, restval="")
        writer.writeheader()
        writer.writerows({key: "N/A" if value is None else value for key, value in line.items()} for line in rows)


def patch(workspace: Path) -> str:
    """O diff contra o projeto inicial, com caminhos neutros."""
    with tempfile.TemporaryDirectory() as folder:
        for name, source in (("inicial", place.PROJECT), ("entregue", workspace)):
            place.copy_project(source, Path(folder, name))
        return subprocess.run(["git", "diff", "--no-index", "--no-color", "inicial", "entregue"], cwd=folder, capture_output=True, text=True, errors="replace").stdout


def package_quality(runs: dict[str, Path], names, target: Path) -> None:
    with zipfile.ZipFile(target, "w") as package:
        blind.put(package, "LEIA.md", GUIDE)
        blind.put(package, "RUBRICA.md", (place.HERE / "RUBRICA.md").read_text())
        blind.put(package, "notas.json", blind.dump({run: {item: None for items in scoring.REVIEWED.values() for item in items} for run in sorted(runs)}))
        for path in sorted(place.PROJECT.rglob("*")):
            if path.is_file() and not set(place.BUILT) & set(path.relative_to(place.PROJECT).parts):
                blind.put(package, f"projeto-inicial/{path.relative_to(place.PROJECT)}", path.read_text())
        for run in sorted(runs):
            folder = runs[run]
            data, judged, _ = load(folder)
            for path in sorted((folder / "workspace").rglob("*")):
                relative = path.relative_to(folder / "workspace")
                if set(place.BUILT) & set(relative.parts) or not path.is_file() or path.is_symlink():
                    continue
                name = f"{run}/codigo/{blind.clean(relative.as_posix(), names)}"
                if (path.suffix.lower() in TEXT or path.name in TEXT) and path.stat().st_size < 500_000:
                    blind.put(package, name, code(path.read_text(errors="replace"), names))
                else:
                    blind.put(package, name + ".omitido.txt", f"arquivo binário ou grande, {path.stat().st_size} bytes\n")
            blind.put(package, f"{run}/mudancas.diff", code(patch(folder / "workspace"), names))
            groups = scoring.automatic(judged["checks"])
            checks = {name: {key: value for key, value in check.items() if key in ("status", "detail")} for name, check in judged["checks"].items()}
            blind.put(package, f"{run}/testes-independentes.json", blind.clean(blind.dump({"pontos": groups, "criterios": checks}), names))
            blind.put(package, f"{run}/testes-do-agente.json", blind.clean(blind.dump(judged["agent_tests"]), names))
            blind.put(package, f"{run}/passos.json", blind.clean(blind.dump(blind.recovery(json.loads((folder / "steps.json").read_text()))), names))
            blind.put(package, f"{run}/resposta-final.txt", blind.clean(data.get("answer") or "não houve resposta final", names))


def package_efficiency(records: dict[str, dict], table: dict, names, target: Path) -> None:
    rows = {run: {"efficiency": table[run], "telemetry": blind.not_available({key: value for key, value in record["telemetry"].items() if key != "checkpoints"})}
            for run, record in sorted(records.items())}
    with zipfile.ZipFile(target, "w") as package:
        blind.put(package, "eficiencia.json", blind.clean(blind.dump(rows), names))


GUIDE = """# Pacote A: qualidade, às cegas

Cada pasta é a entrega de um modelo, com um código sorteado. Nada aqui diz qual modelo é, em que ordem rodou, quanto demorou
ou quanto gastou. Se algo te fizer reconhecer um deles, anote isso junto da nota.

- `projeto-inicial/`: o que todos receberam
- `<código>/mudancas.diff`: comece por aqui
- `<código>/codigo/`: o projeto entregue
- `<código>/testes-independentes.json`: os 70 pontos automáticos, já dados
- `<código>/testes-do-agente.json`: os testes do agente, no código dele e no código inicial
- `<código>/passos.json` e `resposta-final.txt`

Preencha `notas.json` com D e E, conforme `RUBRICA.md`. Os máximos são: `coherence` 5, `readability` 5, `no_needless_change` 5,
`relevance` 3, `coverage` 4 e `detects_regressions` 3. F já é calculado. Entregue as notas antes de abrir o pacote B.
"""

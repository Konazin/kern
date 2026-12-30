"""Os dois pacotes para quem avalia sem saber qual modelo fez o quê."""
from __future__ import annotations

import json
import re
import zipfile
from pathlib import Path

import scoring

# Nomes que um modelo costuma dizer de si mesmo. Os do manifesto entram também.
FAMILIES = ["qwen", "alibaba", "tongyi", "mistral", "ministral", "devstral", "codestral", "magistral", "gemma", "deepseek",
            "llama", "gpt-oss", "chatgpt", "openai", "nemotron", "dory", "phi-?[345]", "granite", "claude", "anthropic",
            "kimi", "glm-?[45]", "minimax", "unsloth", "gguf"]
TEXT = {".py", ".html", ".css", ".js", ".md", ".txt", ".json", ".toml", ".cfg", ".ini", ".sql", ".yml", ".yaml", ".sh", ".svg",
        ".example", ""}
SKIP = {"__pycache__", ".git", ".venv", "venv", "node_modules", ".pytest_cache"}
EPOCH = (2000, 1, 1, 0, 0, 0)
HIDDEN = "[removido]"


def pattern(names: list[str]) -> re.Pattern:
    """`names`: modelos, arquivos e rótulos do manifesto."""
    generic = {"instruct", "chat", "model", "models", "modelo", "modelos", "small", "large", "medium", "mini", "nano", "base", "coder",
               "code", "next", "flash", "thinking", "reasoning", "preview", "heretic", "uncensored"}
    whole, pieces = set(), set()
    for name in filter(None, names):
        name = Path(name).name if "/" in name else name
        whole.add(name)
        # "Devstral Small 2 24B" também não pode aparecer aos pedaços; "small" sozinho é palavra comum.
        pieces.update(piece for piece in re.split(r"[^A-Za-z0-9.]+", name)
                      if len(piece) >= 4 and not piece.isdigit() and piece.lower() not in generic)
    exact = [re.escape(word) for word in sorted(whole, key=len, reverse=True) if word.lower() not in generic]
    exact += [rf"(?<![A-Za-z0-9]){re.escape(piece)}(?![A-Za-z0-9])" for piece in sorted(pieces, key=len, reverse=True)]
    families = [rf"(?<![a-z]){family}[\w.-]*" for family in FAMILIES]
    return re.compile("|".join(exact + families), re.I)


def clean(text: str, names: re.Pattern) -> str:
    text = names.sub(HIDDEN, text)
    text = re.sub(r"/home/[\w.-]+|/root\b", "/home/pessoa", text)
    # Datas de execução contam a ordem das rodadas, e durações contam a velocidade.
    text = re.sub(r"\b20\d\d-\d\d-\d\d[T ]\d\d:\d\d(:\d\d(\.\d+)?)?(Z|[+-]\d\d:?\d\d)?", "[data]", text)
    text = re.sub(r"\b\d\d/[A-Z][a-z]{2}/20\d\d[: ]\d\d:\d\d:\d\d", "[data]", text)
    return re.sub(r"\bin \d+(\.\d+)?s\b|\(\d+(\.\d+)?s\)", "[duração]", text)


def picture(data: bytes) -> bytes:
    """Um PNG só com o desenho, sem os blocos de texto e data."""
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        return data
    out, at = bytearray(data[:8]), 8
    while at + 8 <= len(data):
        size = int.from_bytes(data[at:at + 4], "big")
        if data[at + 4:at + 8] not in (b"tEXt", b"zTXt", b"iTXt", b"tIME", b"eXIf"):
            out += data[at:at + 12 + size]
        at += 12 + size
    return bytes(out)


def recovery(steps: list[dict]) -> list[dict]:
    """O que o modelo fez, passo a passo, sem tempos nem tokens."""
    def short(value, limit):
        text = value if isinstance(value, str) else json.dumps(value, ensure_ascii=False)
        return text if len(text) <= limit else text[:limit] + f"... [{len(text)} letras]"
    return [{"step": number, "tool": step["tool"], "arguments": short(step["arguments"], 600),
             "status": step["status"], "result": short(step["result"] or "", 1500)} for number, step in enumerate(steps, 1)]


def put(package: zipfile.ZipFile, name: str, data: bytes | str) -> None:
    package.writestr(zipfile.ZipInfo(name, EPOCH), data.encode() if isinstance(data, str) else data, zipfile.ZIP_DEFLATED)


def dump(value) -> str:
    return json.dumps(value, ensure_ascii=False, indent=1)


def package_quality(runs: dict[str, Path], names: re.Pattern, target: Path) -> None:
    with zipfile.ZipFile(target, "w") as package:
        put(package, "LEIA.md", GUIDE)
        put(package, "notas.json", dump({run: {item: None for items in scoring.REVIEWED.values() for item in items}
                                         for run in sorted(runs)}))
        for run in sorted(runs):
            folder = runs[run]
            for path in sorted((folder / "workspace").rglob("*")):
                relative = path.relative_to(folder / "workspace")
                if SKIP & set(relative.parts) or not path.is_file() or path.is_symlink():
                    continue
                name = f"{run}/codigo/{clean(relative.as_posix(), names)}"
                if path.suffix.lower() in TEXT and path.stat().st_size < 500_000:
                    put(package, name, clean(path.read_text(errors="replace"), names))
                else:
                    put(package, name + ".omitido.txt", f"arquivo binário ou grande, {path.stat().st_size} bytes\n")
            judged = json.loads((folder / "evaluation/evaluation.json").read_text())
            partial = scoring.score(judged["checks"])
            judged["automatic_score"] = {"approved": partial["approved"], "reasons": partial["reasons"],
                                         **{group: partial["groups"][group] for group in scoring.AUTOMATIC}}
            put(package, f"{run}/testes-independentes.json", clean(dump(judged), names))
            put(package, f"{run}/passos.json", clean(dump(recovery(json.loads((folder / "steps.json").read_text()))), names))
            answer = json.loads((folder / "telemetry.json").read_text()).get("answer")
            put(package, f"{run}/resposta-final.txt", clean(answer or "não houve resposta final", names))
            for shot in sorted((folder / "evaluation/screenshots").glob("*.png")):
                put(package, f"{run}/telas/{shot.name}", picture(shot.read_bytes()))


def package_efficiency(runs: dict[str, Path], names: re.Pattern, target: Path) -> None:
    rows = {}
    for run in sorted(runs):
        data = json.loads((runs[run] / "telemetry.json").read_text())
        judged = json.loads((runs[run] / "evaluation/evaluation.json").read_text())
        for private in ("answer", "kern_report", "warm_up_s"):
            data.pop(private, None)
        rows[run] = {**not_available(data), "efficiency_score": not_available(scoring.efficiency(data, judged["checks"]))}
    with zipfile.ZipFile(target, "w") as package:
        put(package, "eficiencia.json", clean(dump(rows), names))


def not_available(value):
    if isinstance(value, dict):
        return {key: not_available(item) for key, item in value.items()}
    return "N/A" if value is None else value


def leaks(target: Path, names: re.Pattern) -> list[str]:
    """Procura de novo, no pacote pronto, qualquer coisa que diga quem é quem."""
    found = []
    with zipfile.ZipFile(target) as package:
        for item in package.infolist():
            if names.search(item.filename) or item.date_time != EPOCH or "manifest" in item.filename.lower():
                found.append(item.filename)
            text = package.read(item).decode("latin-1") if item.filename.endswith(".png") else package.read(item).decode("utf-8", "replace")
            if item.filename.endswith(".png"):
                if re.search("tEXt|iTXt|tIME|eXIf", text[:400]):
                    found.append(f"{item.filename}: metadados")
            elif hit := names.search(text) or re.search(r"/home/(?!pessoa)\w+", text):
                found.append(f"{item.filename}: {hit[0]}")
    return found


GUIDE = """# Pacote A: qualidade, às cegas

Cada pasta é a entrega de um modelo, com um código sorteado. Nada aqui diz qual modelo é, em que ordem rodou,
quanto demorou ou quanto gastou. Se alguma coisa te fizer reconhecer um deles, anote isso junto da nota.

Em cada pasta: `codigo/`, `telas/` (1440x900 e 390x844), `testes-independentes.json` (já com os pontos automáticos),
`passos.json` (o que o modelo fez, com os erros e as correções) e `resposta-final.txt`.

`not_evaluated` quer dizer que o teste automático não conseguiu verificar, e não que está errado.

Preencha `notas.json`. Os máximos são:

- `visual_quality` 8, `usability` 6, `responsive_accessible` 6
- `organization` 4, `readability` 4, `no_needless_complexity` 2
- `test_quality` 5, `verification_recovery` 5

Entregue as notas antes de abrir o pacote B.
"""

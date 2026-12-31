"""O caminho inteiro com o Kern de verdade e um modelo que só repete respostas prontas. Não mede modelo nenhum."""
from __future__ import annotations

import json
import sys
import tempfile
from datetime import datetime
from pathlib import Path

import evaluate
import place
import scoring

sys.path.insert(1, str(place.HERE.parent / "fullstack"))
from fake_model import FakeModel  # noqa: E402

PLAYS = {
    # nome: (o que escreve, espera por resposta, limite, extra). Um resolve, um não faz nada e um estoura o tempo.
    "alfa": ("referencia", 0.0, 600, 60),
    "beta": (None, 0.0, 600, 60),
    "gama": ("referencia", 4.0, 24, 12),
}


def simulated(name: str, fixture: Path | None, delay: float) -> FakeModel:
    with tempfile.TemporaryDirectory() as empty:
        model = FakeModel(fixture or Path(empty), delay)
    if name == "alfa":
        model.replies += [[("run_command", {"command": "mvn -q test"})]]
    # O nome que o servidor diz é o da ordem sorteada, para a conferência do runner também ser ensaiada.
    handler = model.server.RequestHandlerClass
    original = handler.answer
    handler.answer = lambda self, value, kind="application/json": original(
        self, json.loads(json.dumps(value).replace("Modelo-Simulado-7B", f"Modelo-Simulado-{name}")) if isinstance(value, dict) else value, kind)
    return model


def rehearse(args) -> None:
    import inventory
    import runner

    args.batch = f"ensaio-{datetime.now():%Y%m%d-%H%M%S}"
    args.models = Path(tempfile.mkstemp(suffix=".json")[1])
    args.models.write_text(json.dumps([{"name": f"Modelo-Simulado-{name}", "file": f"Modelo-Simulado-{name}", "aliases": ["Modelo-Simulado"], "server": []} for name in PLAYS]))
    args.config, args.note, args.desktop_vram, args.later = place.HERE / "kern.toml", "ensaio", None, False
    inventory.plan(args)
    batch, found = inventory.Batch(args.batch), {}
    while model := batch.next():
        name = model["name"].removeprefix("Modelo-Simulado-")
        fixture, delay, args.limit, args.extra = PLAYS[name]
        # Os mesmos quatro momentos, em escala.
        args.checkpoints = [round(minute * args.limit / 1800 / 10, 3) for minute in runner.CHECKPOINTS] if name == "alfa" else \
            [round(minute * args.limit / 1800, 3) for minute in runner.CHECKPOINTS]
        with simulated(name, evaluate.PRIVATE / fixture if fixture else None, delay) as fake:
            args.url = fake.url
            found[name] = batch.folder / "runs" / inventory.run(args)["id"]
    data = {name: json.loads((folder / "telemetry.json").read_text()) for name, folder in found.items()}
    judged = {name: json.loads((folder / "evaluation/evaluation.json").read_text()) for name, folder in found.items()}
    points = {name: json.loads((folder / "checkpoints.json").read_text()) for name, folder in found.items()}
    good, idle, late = data["alfa"], data["beta"], data["gama"]
    checks = {
        "todos começaram do mesmo projeto": len({item["initial_fingerprint"] for item in data.values()}) == 1,
        "quem aplica a solução ganha os 70": points["alfa"]["final"]["automatic"] == 70,
        "quem não faz nada fica com a nota do projeto inicial": points["beta"]["final"]["automatic"] == inventory.baseline(),
        "quem não faz nada não ganha autonomia": not any(scoring.autonomy(idle, judged["beta"]["checks"]).values()),
        "terminou sozinho": good["end"] == "kern_finished" and not good["overtime_s"],
        "os testes rodaram depois da última mudança": good["verified_last_change"] is True and idle["verified_last_change"] is False,
        "compilação e testes foram cronometrados": good["times"]["compile_s"] > 0 and good["times"]["tests_s"] > 0,
        "o aviso chegou e o tempo extra foi contado": late["noticed_s"] is not None and late["end"] == "time_limit" and late["overtime_s"] == 12,
        "o trabalho parcial ficou": bool(late["diff"]["main"]["files"]),
        "quatro momentos e o final em cada rodada": all(len(item["checkpoints"]) == 5 for item in data.values()),
        "momentos depois do fim não têm nota": all("automatic" not in point for item in points.values() for point in item.values() if point["status"] != "ok"),
        "a suíte privada não aparece para o agente": not place.exposed(args.envs, batch.folder / "sonda", place.HERE, evaluate.PRIVATE, evaluate.PRIVATE / "suite", batch.folder, Path.home() / "Projects"),
    }
    inventory.package(args)
    args.review, args.reveal, args.summary = None, True, False
    table = inventory.rank(args)
    inventory.audits(args)
    ids = {name: folder.name for name, folder in found.items()}
    checks["fazer nada depressa não entra na eficiência"] = table["efficiency"][ids["beta"]]["index"] is None and table["efficiency"][ids["alfa"]]["index"] is not None
    checks["nenhum critério ficou sem avaliação"] = all(not item["problems"] and "not_evaluated" not in {c["status"] for c in item["checks"].values()} for item in judged.values())
    for name, passed in checks.items():
        print(f"{'ok  ' if passed else 'RUIM'} {name}")
    (batch.folder / "ensaio.json").write_text(json.dumps(checks, ensure_ascii=False, indent=1))
    args.models.unlink()
    if not all(checks.values()):
        raise SystemExit(1)
    print("\nensaio completo: tudo certo")

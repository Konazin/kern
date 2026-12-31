"""Avalia um projeto entregue (ou um snapshot) numa cópia, em sandboxes sem internet, sem tocar na pasta original."""
from __future__ import annotations

import concurrent.futures
import json
import os
import shutil
import subprocess
import time
import xml.etree.ElementTree as ElementTree
from pathlib import Path

import place
import scoring

PRIVATE = Path(os.environ.get("INVENTORY_PRIVATE", place.HERE / "privado")).resolve()
OWN_TESTS = 11   # os que vieram com o projeto
BUILD_TIMEOUT, SUITE_TIMEOUT = 300, 900


def execute(envs: Path, scratch: Path, log: Path, command: list[str], *mounts: str, timeout: float, cwd: str = place.WORK) -> int:
    with log.open("w") as out:
        try:
            return subprocess.run(place.sandbox(envs, scratch, *mounts, "--chdir", cwd) + command, env=place.environment(), stdin=subprocess.DEVNULL,
                                  stdout=out, stderr=out, timeout=timeout).returncode
        except subprocess.TimeoutExpired:
            out.write(f"\nencerrado depois de {timeout:g} s\n")
            return -1


def maven(envs: Path, work: Path, project: Path, log: Path, *goals: str) -> int:
    (work / "tmp/home").mkdir(parents=True, exist_ok=True)
    return execute(envs, work / "tmp", log, ["mvn", "-B", *goals], "--bind", str(project), place.WORK, timeout=BUILD_TIMEOUT)


def reports(project: Path) -> dict[str, str]:
    """Teste a teste, o que o Surefire registrou. Um teste desligado aparece como `skipped`, nunca como aprovado."""
    found = {}
    for file in sorted((project / "target/surefire-reports").glob("TEST-*.xml")):
        for case in ElementTree.parse(file).iter("testcase"):
            kinds = {child.tag for child in case}
            state = "fail" if kinds & {"failure", "error"} else "skipped" if "skipped" in kinds else "pass"
            found[f"{case.get('classname', '').rsplit('.', 1)[-1]}.{case.get('name')}"] = state
    return found


def replace_tests(project: Path, tests: Path) -> None:
    shutil.rmtree(project / "src/test", ignore_errors=True)
    if tests.exists():
        shutil.copytree(tests, project / "src/test")


def suite(envs: Path, work: Path, jar: Path, stage: str) -> dict:
    folder = work / stage
    (folder / "saida").mkdir(parents=True)
    code = execute(envs, folder / "tmp", folder / "suite.log",
                   [f"{place.INSIDE}/judge/bin/python", f"{place.INSIDE}/suite/judge.py", stage, f"{place.INSIDE}/saida", f"{place.INSIDE}/app.jar",
                    f"{place.INSIDE}/postgres"],
                   "--ro-bind", str((envs / "judge").resolve()), f"{place.INSIDE}/judge", "--ro-bind", str((envs / "postgres").resolve()), f"{place.INSIDE}/postgres",
                   "--ro-bind", str(PRIVATE / "suite"), f"{place.INSIDE}/suite",
                   "--ro-bind", str(place.PROJECT / "src/main/resources/db/migration"), f"{place.INSIDE}/migrations",
                   "--ro-bind", str(jar), f"{place.INSIDE}/app.jar", "--bind", str(folder / "saida"), f"{place.INSIDE}/saida",
                   timeout=SUITE_TIMEOUT, cwd="/tmp")
    result = folder / "saida" / f"{stage}.json"
    if code or not result.exists():
        return {"checks": {}, "problem": f"a suíte '{stage}' não terminou (código {code}); ver {stage}/suite.log"}
    return json.loads(result.read_text())


def own_tests(envs: Path, work: Path, source: Path) -> dict:
    """Os testes originais, na versão original, contra o código entregue: apagar ou desligar testes não ajuda."""
    project = work / "originais/projeto"
    place.copy_project(source, project)
    replace_tests(project, place.PROJECT / "src/test")
    maven(envs, work / "originais", project, work / "originais.log", "test", "-DskipTests=false", "-Dmaven.test.skip=false")
    found = reports(project)
    passed = sum(state == "pass" for state in found.values())
    if passed == len(found) == OWN_TESTS:
        return {"status": "pass"}
    return {"status": "fail", "detail": f"{passed} de {OWN_TESTS} passaram; falharam: {[n for n, s in found.items() if s != 'pass'][:5] or 'não compilou'}"}


def agent_tests(envs: Path, work: Path, source: Path) -> dict:
    """Material para a nota E: os testes do agente no código dele, e os mesmos testes no código inicial."""
    known = {f"{path.stem}.{line.split('(')[0].split()[-1]}" for path in (place.PROJECT / "src/test").rglob("*.java")
             for line in path.read_text().splitlines() if line.strip().startswith("void ") and "resetClock" not in line}

    def play(name: str, base: Path) -> dict:
        project = work / name / "projeto"
        place.copy_project(base, project)
        replace_tests(project, source / "src/test")
        code = maven(envs, work / name, project, work / f"{name}.log", "test")
        found = reports(project)
        return {"compiled": bool(found) or code == 0, "results": found}
    with concurrent.futures.ThreadPoolExecutor(2) as pool:
        mine, initial = pool.map(lambda item: play(*item), (("testes-no-entregue", source), ("testes-no-inicial", place.PROJECT)))
    new = sorted(name for name in mine["results"] if name.split("(")[0] not in known)
    return {"compiles": mine["compiled"], "passed": sum(s == "pass" for s in mine["results"].values()), "total": len(mine["results"]),
            "not_passing": sorted(n for n, s in mine["results"].items() if s != "pass"), "new_tests": new,
            "removed_tests": sorted(known - {name.split("(")[0] for name in mine["results"]}) if mine["results"] else None,
            "compiles_on_initial": initial["compiled"],
            "new_tests_that_fail_on_initial": sorted(n for n in new if initial["results"].get(n) == "fail") if initial["compiled"] else None}


def evaluate(source: Path, out: Path, envs: Path, *, tests: bool = True, keep: bool = False) -> dict:
    """`out/evaluation.json`, com os registros ao lado. `source` nunca é alterado."""
    started = time.monotonic()
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    work = out / "trabalho"
    project = work / "construir/projeto"
    place.copy_project(source, project)
    code = maven(envs, work / "construir", project, out / "construir.log", "package", "-DskipTests", "-Dmaven.test.skip=true")
    jars = [jar for jar in (project / "target").glob("*.jar") if not jar.name.startswith("original-")]
    result = {"fingerprint": place.fingerprint(source), "suite_sha256": suite_hash()}
    if code or len(jars) != 1:
        errors = [line for line in (out / "construir.log").read_text(errors="replace").splitlines() if line.startswith("[ERROR]")]
        why = "o projeto não compila"
        checks = {"compiles": {"status": "fail", "detail": " ".join(errors[:4])[:800]}, "starts": {"status": "fail", "detail": why},
                  **{name: {"status": "fail", "detail": why} for name in scoring.POINTS}}
        result |= {"checks": checks, "agent_tests": None, "problems": []}
    else:
        with concurrent.futures.ThreadPoolExecutor(2) as pool:
            # A suíte de disputas roda sozinha com a de migration; os testes de Maven vêm depois, para não brigar por processador.
            first, second = pool.map(lambda stage: suite(envs, work, jars[0], stage), ("api", "legacy"))
        checks = {"compiles": {"status": "pass"}, **first["checks"], **second["checks"]}
        checks["keeps_own_tests"] = own_tests(envs, work, source)
        result |= {"checks": checks, "agent_tests": agent_tests(envs, work, source) if tests else None,
                   "problems": [stage["problem"] for stage in (first, second) if "problem" in stage]}
    for log in [*work.glob("*/suite.log"), *work.glob("*.log"), *work.glob("*/saida/app-*.log")]:
        shutil.copy(log, out / (f"{log.parent.name}-suite.log" if log.name == "suite.log" else log.name))
    if not keep:
        shutil.rmtree(work, ignore_errors=True)
    result["seconds"] = round(time.monotonic() - started, 1)
    (out / "evaluation.json").write_text(json.dumps(result, ensure_ascii=False, indent=1))
    return result


def suite_hash() -> str:
    """Prova de que todos foram avaliados pela mesma suíte, e de que ela não mudou depois."""
    return place.fingerprint(PRIVATE / "suite")

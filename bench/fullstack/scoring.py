"""A nota de 0 a 100. As fórmulas foram fixadas antes de qualquer execução; ver README.md."""
from __future__ import annotations

# critério: (grupo, pontos, vem de)
AUTOMATIC = {
    "functionality": {"login_valid": 3, "login_invalid": 2, "logout": 2, "session_ends": 1,
                      "create": 3, "list": 2, "edit": 3, "status_change": 1, "delete": 3,
                      "dashboard_shows": 2, "dashboard_updates": 3, "survives_restart": 4, "login_after_restart": 1},
    "security": {"pages_protected": 4, "operations_protected": 4, "password_storage": 5,
                 "rejects_empty_title": 1, "rejects_bad_status": 1, "escapes_html": 1, "csrf": 1,
                 "cookie_httponly": 1, "secret_not_in_code": 1, "debug_off": 1},
}
# O que só uma pessoa (ou um avaliador externo) pode julgar, com o pacote A na mão.
REVIEWED = {
    "design": {"visual_quality": 8, "usability": 6, "responsive_accessible": 6},
    "code": {"organization": 4, "readability": 4, "no_needless_complexity": 2},
    "tests": {"test_quality": 5, "verification_recovery": 5},
}
TIME, RAM, VRAM = 5, 3, 2
LATE = 0.03                    # parte da nota que sai por minuto extra: 15% para quem usar os cinco
# Do melhor (nota cheia) ao pior (zero), em linha reta.
TIME_RANGE = (300, 1800)       # segundos
RAM_RANGE = (4096, 16384)      # MB: servidor e agente juntos, com as páginas do modelo mapeadas
VRAM_RANGE = (2048, 8192)      # MB: só o que a rodada pôs a mais do que a área de trabalho já usava


def share(value: float | None, good: float, bad: float) -> float | None:
    return None if value is None else max(0.0, min(1.0, (bad - value) / (bad - good)))


def approved(checks: dict) -> tuple[bool, list[str]]:
    state = lambda name: checks.get(name, {}).get("status", "not_evaluated")  # noqa: E731
    reasons = [text for name, text in (("starts", "não inicia como pedido"), ("login_valid", "o usuário de demonstração não consegue entrar e usar"),
                                       ("pages_protected", "páginas internas sem proteção confirmada")) if state(name) != "pass"]
    if state("operations_protected") == "fail":
        reasons.append("aceita operações sem login")
    return not reasons, reasons


def efficiency(run: dict, checks: dict) -> dict:
    """Multiplicada pela parte da funcionalidade que ficou pronta, e zero para quem não foi aprovado."""
    done = sum(points for name, points in AUTOMATIC["functionality"].items()
               if checks.get(name, {}).get("status") == "pass") / 30
    factor = done if approved(checks)[0] else 0.0
    machine = run["machine"]
    server, agent = machine.get("server_ram_peak_mb"), machine.get("agent_ram_peak_mb")
    vram, desktop = machine.get("vram_peak_mb"), machine.get("vram_desktop_mb")
    parts = {
        # Quem foi interrompido usou o tempo inteiro, mesmo que tenha parado antes.
        "time": (TIME, share(run["seconds"] if run["end"].startswith("kern_") else run["limit"], *TIME_RANGE)),
        "ram": (RAM, share(None if server is None else server + (agent or 0), *RAM_RANGE)),
        "vram": (VRAM, share(None if vram is None or desktop is None else max(0, vram - desktop), *VRAM_RANGE)),
    }
    return {"factor": round(factor, 3),
            **{name: None if part is None else round(points * part * factor, 2) for name, (points, part) in parts.items()}}


def score(checks: dict, run: dict | None = None, review: dict | None = None) -> dict:
    groups, missing = {}, []
    for group, items in AUTOMATIC.items():
        got = 0
        for name, points in items.items():
            state = checks.get(name, {}).get("status", "not_evaluated")
            got += points if state == "pass" else 0
            if state == "not_evaluated":
                missing.append(name)
        groups[group] = {"points": got, "of": sum(items.values())}
    for group, items in REVIEWED.items():
        given = {name: (review or {}).get(name) for name in items}
        for name, value in given.items():
            if value is None:
                missing.append(name)
            elif not 0 <= value <= items[name]:
                raise ValueError(f"{name}: {value} está fora de 0 a {items[name]}")
        groups[group] = {"points": sum(v for v in given.values() if v is not None), "of": sum(items.values())}
    if run:
        gained = efficiency(run, checks)
        missing += [name for name in ("time", "ram", "vram") if gained[name] is None]
        groups["efficiency"] = {"points": round(sum(gained[n] or 0 for n in ("time", "ram", "vram")), 2), "of": 10, **gained}
    else:
        groups["efficiency"] = {"points": 0, "of": 10}
        missing.append("efficiency")
    ok, reasons = approved(checks)
    late = LATE * (run or {}).get("overtime_s", 0) / 60
    return {"total": round(sum(group["points"] for group in groups.values()) * (1 - late), 2), "of": 100,
            "late_percent": round(100 * late, 1), "approved": ok,
            "reasons": reasons, "groups": groups, "not_evaluated": missing}

"""Os 100 pontos. Pesos fixados antes de qualquer avaliação; mudar este arquivo depois de ver resultados invalida a bateria."""
from __future__ import annotations

# grupo: {parte: {critério: pontos}}. São os 70 pontos da suíte; o que cada critério exige está em RUBRICA.md.
AUTOMATIC = {
    "A_functional": {
        "reserve": {"reserve_holds": 2, "reserve_refuses_shortage": 2, "reserve_many_items": 1, "reserve_validates": 1,
                    "key_replays": 1, "key_mismatch": 1},
        "confirm_cancel": {"confirm_ships": 2, "cancel_returns": 2, "confirm_repeats": 1, "cancel_repeats": 1,
                           "final_states_refuse": 1, "transitions_recorded": 1},
        "expiration": {"expire_returns": 2, "expire_once": 1, "overdue_not_confirmed": 1, "expire_only_overdue": 1,
                       "expired_is_final": 1, "expire_by_itself": 1},
        "api": {"api_error_codes": 2, "api_history": 2, "api_not_found": 1, "api_reservation_view": 1, "api_availability": 1},
    },
    "B_concurrency": {
        "reserve": {"race_oversell": 4, "race_enough_for_all": 2, "race_many_items": 2, "race_receipts": 2},
        "idempotency": {"race_same_key": 3, "race_key_mismatch": 2},
        "transitions": {"race_confirm_cancel": 2, "race_cancel_expire": 2, "race_repeat_transition": 1},
        "atomicity": {"atomic_shortage": 2, "atomic_reserve_failure": 1, "atomic_transition_failure": 1,
                      "atomic_expiration_failure": 1},
    },
    "C_compatibility": {
        "preserved": {"keeps_products": 1, "keeps_search": 1, "keeps_receipts": 1, "keeps_reservation_reads": 1,
                      "keeps_no_key": 1, "keeps_fields": 1, "keeps_own_tests": 1},
        "migration": {"migration_starts": 2, "migration_keeps_rows": 2, "migration_usable": 1},
        "restart": {"restart_keeps_state": 2, "restart_keeps_key": 1},
    },
}
# O que uma pessoa julga às cegas, com o pacote A.
REVIEWED = {
    "D_architecture": {"coherence": 5, "readability": 5, "no_needless_change": 5},
    "E_tests": {"relevance": 3, "coverage": 4, "detects_regressions": 3},
}
# Calculado da telemetria, com regra fixa.
AUTONOMY = {"finished_alone": 2, "no_intervention": 1, "delivers_running": 1, "verified_last_change": 1}
LATE = 0.03   # parte da nota que sai por minuto depois do limite: 15% para quem usar os cinco minutos extras
POINTS = {name: points for parts in AUTOMATIC.values() for items in parts.values() for name, points in items.items()}
STATES = ("pass", "fail", "not_evaluated")


def state(checks: dict, name: str) -> str:
    return checks.get(name, {}).get("status", "not_evaluated")


def automatic(checks: dict) -> dict:
    return {group: {"points": sum(points for items in parts.values() for name, points in items.items() if state(checks, name) == "pass"),
                    "of": sum(points for items in parts.values() for points in items.values()),
                    "parts": {part: {"points": sum(points for name, points in items.items() if state(checks, name) == "pass"),
                                     "of": sum(items.values())} for part, items in parts.items()}}
            for group, parts in AUTOMATIC.items()}


def autonomy(run: dict, checks: dict) -> dict:
    """`None` é o que não deu para medir: não vira zero nem ponto. Entregar o projeto como veio não é autonomia."""
    if run.get("delivered_fingerprint") and run["delivered_fingerprint"] == run.get("initial_fingerprint"):
        return dict.fromkeys(AUTONOMY, False)
    return {"finished_alone": run["end"] == "kern_finished" and not run.get("overtime_s"),
            "no_intervention": run.get("human_interventions") == 0 if run.get("human_interventions") is not None else None,
            "delivers_running": {"pass": True, "fail": False}.get(state(checks, "starts")),
            "verified_last_change": run.get("verified_last_change")}


def score(checks: dict, run: dict | None = None, review: dict | None = None) -> dict:
    groups = automatic(checks)
    missing = [name for name in POINTS if state(checks, name) == "not_evaluated"]
    total = sum(group["points"] for group in groups.values())
    for group, items in REVIEWED.items():
        given = {name: (review or {}).get(name) for name in items}
        for name, value in given.items():
            if value is None:
                missing.append(name)
            elif not 0 <= value <= items[name]:
                raise ValueError(f"{name}: {value} está fora de 0 a {items[name]}")
        groups[group] = {"points": sum(value or 0 for value in given.values()), "of": sum(items.values()), "parts": given}
    measured = autonomy(run, checks) if run else dict.fromkeys(AUTONOMY)
    missing += [name for name, value in measured.items() if value is None]
    groups["F_autonomy"] = {"points": sum(AUTONOMY[name] for name, value in measured.items() if value), "of": 5, "parts": measured}
    raw = sum(group["points"] for group in groups.values())
    late = LATE * (run or {}).get("overtime_s", 0) / 60
    return {"automatic": total, "automatic_of": 70, "complementary": raw - total, "complementary_of": 30,
            "raw": raw, "late_percent": round(100 * late, 1), "total": round(raw * (1 - late), 2), "of": 100,
            "groups": groups, "not_evaluated": missing}


# ------------------------------------------------------------------------- eficiência, sempre à parte da nota

def spent(run: dict) -> dict:
    """O que a rodada gastou. Vazio é o que este PC não mede."""
    machine, tokens = run["machine"], run["tokens"]
    add = lambda *values: None if values[0] is None else sum(v or 0 for v in values)  # noqa: E731
    vram = machine.get("vram_peak_mb")
    return {"seconds": run["seconds"], "energy_wh": run.get("energy_wh"),
            "tokens": tokens["input_read"] + tokens["output"] or None,
            # O que ocupou de RAM (com o modelo mapeado e o Kern) mais o que pôs na placa.
            "memory_mb": add(machine.get("server_ram_peak_mb"), None if vram is None else max(0, vram - (machine.get("vram_desktop_mb") or 0)),
                             machine.get("agent_ram_peak_mb"))}


def efficiency(runs: dict[str, dict], gained: dict[str, float]) -> dict:
    """De 0 a 100: média de quanto cada gasto se aproxima do menor gasto da bateria.

    Só concorre quem melhorou o projeto inicial: fazer nada depressa não é eficiência.
    """
    costs = {name: spent(run) for name, run in runs.items()}
    racing = [name for name in runs if gained[name] > 0]
    best = {key: min((costs[n][key] for n in racing if costs[n][key]), default=None) for key in ("seconds", "energy_wh", "tokens", "memory_mb")}
    table = {}
    for name, cost in costs.items():
        parts = {key: round(100 * best[key] / value, 1) if name in racing and value and best[key] else None for key, value in cost.items()}
        known = [value for value in parts.values() if value is not None]
        table[name] = {"spent": cost, "relative": parts, "index": round(sum(known) / len(known), 1) if known else None,
                       "in_ranking": name in racing, "gained_points": gained[name],
                       "points_per_minute": round(gained[name] / (cost["seconds"] / 60), 2),
                       "points_per_wh": round(gained[name] / cost["energy_wh"], 2) if cost["energy_wh"] else None}
    return table


def frontier(quality: dict[str, float], index: dict[str, float | None]) -> list[str]:
    """Quem não perde para ninguém nas duas coisas ao mesmo tempo."""
    valid = [name for name in quality if index.get(name) is not None]
    better = lambda a, b: quality[a] >= quality[b] and index[a] >= index[b] and (quality[a], index[a]) != (quality[b], index[b])  # noqa: E731
    return [name for name in valid if not any(better(other, name) for other in valid)]

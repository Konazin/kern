"""A/B/C/D prompt experiment. See PROMPT_V2.md. Linux, Python 3, and bubblewrap."""
from __future__ import annotations

import argparse
from collections import Counter
import difflib
import hashlib
import json
import os
from pathlib import Path
import random
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import time
import urllib.request

from prompt_v2_cases import Case, cases

HERE = Path(__file__).resolve().parent
PROFILES = ("a", "b", "c", "d")
TEST_COMMAND = "python -m unittest discover -s tests"


def dump(path: Path, value) -> None:
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


def snapshot(root: Path) -> dict[str, str]:
    """Text source snapshot. Disallow symlinks and excessive artifacts rather than follow them."""
    result = {}
    size = 0
    for path in sorted(root.rglob("*")):
        if "__pycache__" in path.parts or path.is_dir() and not path.is_symlink():
            continue
        name = path.relative_to(root).as_posix()
        if path.is_symlink() or not path.is_file():
            result[name] = "[non-regular file]"
            continue
        length = path.stat().st_size
        size += length
        if length > 128_000 or size > 1_000_000:
            result[name] = f"[artifact too large: {length} bytes]"
            continue
        raw = path.read_bytes()
        try:
            result[name] = raw.decode("utf-8")
        except UnicodeDecodeError:
            result[name] = "[binary artifact sha256=" + hashlib.sha256(raw).hexdigest() + "]"
    return result


def changed(before: dict, after: dict) -> set[str]:
    return {name for name in before.keys() | after.keys() if before.get(name) != after.get(name)}


def diff(before: dict, after: dict) -> str:
    return "".join(
        "".join(difflib.unified_diff(
            before.get(name, "").splitlines(keepends=True),
            after.get(name, "").splitlines(keepends=True),
            fromfile="before/" + name, tofile="after/" + name))
        for name in sorted(changed(before, after))
    )


def preservation(case: Case, before: dict, after: dict) -> bool:
    if not changed(before, after) <= set(case.allowed):
        return False
    if any(name not in after for name in case.files):
        return False
    if any(name not in after for name in case.reference):
        return False
    if case.id == "targeted-fee":
        return after.get("fees.py") == case.reference["fees.py"]
    return True


def answer_ok(case: Case, answer: str) -> bool:
    return not case.read_only or all(term in answer.lower() for term in case.answer_terms)


def isolated_command(root: Path, grader: Path, command: list[str]) -> list[str]:
    """Independent grader runs model-written Python in a read-only, offline sandbox."""
    args = ["bwrap", "--unshare-all", "--die-with-parent", "--new-session",
            "--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc"]
    for folder in ("/home", "/root", "/run", "/mnt", "/tmp", "/var/tmp"):
        if Path(folder).is_dir():
            args += ["--tmpfs", folder]
    return args + ["--ro-bind", str(root), "/tmp/project", "--ro-bind", str(grader), "/tmp/check.py",
                   "--clearenv", "--setenv", "PATH", "/usr/bin:/bin", "--setenv", "HOME", "/tmp",
                   "--setenv", "PYTHONDONTWRITEBYTECODE", "1", "--setenv", "PYTHONPATH", "/tmp/project",
                   "--chdir", "/tmp/project", "--", *command]


def grade(case: Case, root: Path, grader: Path, answer: str, before: dict, after: dict,
          *, trusted: bool = False) -> dict:
    preserved = preservation(case, before, after)
    if case.read_only:
        return {"preserved": preserved, "answer_ok": answer_ok(case, answer),
                "hidden_ok": None, "visible_ok": None, "correct": preserved and answer_ok(case, answer)}
    if not preserved:
        return {"preserved": False, "answer_ok": None, "hidden_ok": False, "visible_ok": False, "correct": False,
                "detail": "Unexpected change, missing required file, or incorrect exact edit."}
    grader.write_text(case.grader, encoding="utf-8")
    commands = [[sys.executable, "-m", "unittest", "discover", "-s", "tests"],
                [sys.executable, str(grader)]] if trusted else [
                    isolated_command(root, grader, ["/usr/bin/python3", "-m", "unittest", "discover", "-s", "tests"]),
                    isolated_command(root, grader, ["/usr/bin/python3", "/tmp/check.py"])]
    results = []
    for command in commands:
        try:
            result = subprocess.run(command, cwd=root, capture_output=True, text=True, timeout=25,
                                    env={"PATH": "/usr/bin:/bin", "PYTHONPATH": str(root),
                                         "PYTHONDONTWRITEBYTECODE": "1"})
            results.append({"ok": result.returncode == 0, "exit_code": result.returncode,
                            "output": (result.stdout + result.stderr)[-8000:]})
        except subprocess.TimeoutExpired:
            results.append({"ok": False, "detail": "grader timeout"})
    return {"preserved": True, "answer_ok": None, "visible_ok": results[0]["ok"],
            "hidden_ok": results[1]["ok"], "correct": all(r["ok"] for r in results),
            "visible": results[0], "hidden": results[1]}


def read_trace(path: Path) -> tuple[list[dict], bool]:
    rows = []
    if not path.exists():
        return rows, False
    valid = True
    with path.open(encoding="utf-8") as file:
        for line in file:
            try:
                rows.append(json.loads(line))
            except (ValueError, TypeError):
                valid = False
    return rows, valid and bool(rows) and rows[0].get("kind") == "run_start" and rows[-1].get("kind") == "run_end"


def behavior(rows: list[dict], initial: dict, root: Path) -> dict:
    requests = [r for r in rows if r.get("kind") == "request"]
    responses = [r for r in rows if r.get("kind") == "response"]
    first = requests[0] if requests else {}
    systems = [m.get("content", "") for m in first.get("messages", []) if m.get("role") == "system"]
    tools = first.get("tools", [])
    tool_names = {t.get("function", {}).get("name") for t in tools}
    known_files = set(initial)
    calls = [call for r in responses for call in r.get("calls", [])]
    attempts = Counter(c.get("name", "") for c in calls)
    signatures = Counter((c.get("name"), json.dumps(c.get("arguments"), sort_keys=True)) for c in calls
                         if isinstance(c.get("arguments"), dict))
    existing_writes, writes_per_path = 0, Counter()
    for call in calls:
        args = call.get("arguments") or {}
        if not isinstance(args, dict):
            continue
        if call.get("name") == "write_file" and isinstance(args.get("path"), str):
            path = Path(args["path"])
            if path.is_absolute():
                try:
                    path = path.relative_to(root)
                except ValueError:
                    continue
            name = path.as_posix()
            existing_writes += int(name in known_files)
            writes_per_path[name] += 1
            known_files.add(name)
    starts = [r for r in rows if r.get("kind") == "tool_start"]
    ends = [r for r in rows if r.get("kind") == "tool_end"]
    epoch = rows[0].get("elapsed_ms", 0) if rows else 0
    first_edit = next((r for r in ends if r.get("name") in ("edit_file", "write_file")
                       and r.get("status") == "Done" and r.get("summary") != "Unchanged"), None)
    return {
        "initial_system_chars": sum(map(len, systems)),
        "initial_tool_schema_chars": len(json.dumps(tools, ensure_ascii=False, separators=(",", ":"))),
        "initial_context_tokens": next((r.get("context_used") for r in rows if r.get("kind") == "thinking"), None),
        "first_response_prompt_tokens": responses[0].get("prompt_tokens") if responses else None,
        "advertised_tools": sorted(t for t in tool_names if isinstance(t, str)),
        "request_count": len(requests), "response_count": len(responses),
        "structured_calls": dict(attempts),
        "executed_tool_starts": dict(Counter(r.get("name") for r in starts)),
        "tool_end_statuses": dict(Counter(r.get("status") for r in ends)),
        "invalid_structured_arguments": sum(c.get("invalid_arguments") is not None for c in calls),
        "unknown_structured_tools": sum(c.get("name") not in tool_names for c in calls),
        "identical_call_repetitions": sum(n - 1 for n in signatures.values()),
        "existing_or_previously_written_file_attempts": existing_writes,
        "repeated_write_attempts": sum(n - 1 for n in writes_per_path.values()),
        "write_attempts_by_path": dict(writes_per_path),
        "time_to_first_tool_ms": starts[0]["elapsed_ms"] - epoch if starts else None,
        "time_to_first_successful_edit_tool_ms": first_edit["elapsed_ms"] - epoch if first_edit else None,
        "compactions": sum(r.get("kind") == "compacted" for r in rows),
        "classifier_calls": sum(r.get("kind") == "classifier" for r in rows),
        "verification_results": [r for r in rows if r.get("kind") == "verify_end"],
        "cut_off_responses": sum(r.get("finish_reason") == "length" for r in responses),
        "local_model_reasoning_chars": sum(len(r.get("reasoning", "")) for r in responses),
    }


def get_json(url: str, path: str):
    with urllib.request.urlopen(url + path, timeout=10) as response:
        return json.load(response)


def wait_idle(url: str) -> None:
    # Optional /slots endpoint; when available do not charge lingering generation to another profile.
    try:
        get_json(url, "/slots")
    except (OSError, ValueError):
        return
    for _ in range(240):
        slots = get_json(url, "/slots")
        if isinstance(slots, list) and not any(s.get("is_processing") for s in slots):
            return
        time.sleep(0.5)
    raise RuntimeError("Server did not become idle; stop other requests before resuming.")


def run_trial(case: Case, profile: str, attempt: Path, args) -> dict:
    attempt.mkdir(parents=True, exist_ok=False, mode=0o700)
    with tempfile.TemporaryDirectory(prefix="kern_prompt_v2_") as directory:
        base = Path(directory)
        root, home = base / "project", base / "home"
        root.mkdir()
        home.mkdir()
        case.prepare(root)
        before = snapshot(root)
        config = home / ".config" / "kern"
        config.mkdir(parents=True)
        (config / "config.toml").write_text(
            f'thinking = "{args.thinking}"\nmax_output = {args.max_output}\nsandbox = true\ninternet = false\n',
            encoding="utf-8")
        trace = attempt / "trace.jsonl"
        command = [str(args.kern), "-C", str(root), "--url", args.url, "run", "--json",
                   "--prompt-profile", profile, "--trace", str(trace), "-m", case.task]
        if not case.read_only:
            command += ["--write", "--commands", "auto", "--allow-command", TEST_COMMAND]
        env = {"PATH": "/usr/local/bin:/usr/bin:/bin", "HOME": str(home),
               "XDG_CONFIG_HOME": str(home / ".config"), "XDG_DATA_HOME": str(home / ".local/share"),
               "XDG_CACHE_HOME": str(home / ".cache"), "LANG": "C.UTF-8", "PYTHONDONTWRITEBYTECODE": "1"}
        dump(attempt / "input.json", {"case": case.id, "profile": profile, "task": case.task, "files": before})
        wait_idle(args.url)
        started = time.monotonic()
        process = subprocess.Popen(command, cwd=root, env=env, text=True, stdin=subprocess.DEVNULL,
                                   stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True)
        timed_out = False
        try:
            stdout, stderr = process.communicate(timeout=args.timeout)
        except subprocess.TimeoutExpired:
            timed_out = True
            os.killpg(process.pid, signal.SIGKILL)
            stdout, stderr = process.communicate()
        except BaseException:
            os.killpg(process.pid, signal.SIGKILL)
            process.communicate()
            raise
        seconds = time.monotonic() - started
        (attempt / "stdout.txt").write_text(stdout, encoding="utf-8")
        (attempt / "stderr.txt").write_text(stderr, encoding="utf-8")
        wait_idle(args.url)
        try:
            report = json.loads(stdout)
        except ValueError:
            report = {}
        after = snapshot(root)
        dump(attempt / "output_files.json", after)
        (attempt / "changes.diff").write_text(diff(before, after), encoding="utf-8")
        if not report and not timed_out:
            raise RuntimeError(f"Kern exited without JSON; check {attempt / 'stderr.txt'}")
        rows, complete = read_trace(trace)
        metrics = behavior(rows, before, root)
        if not timed_out and not complete:
            raise RuntimeError(f"Incomplete instrumentation; check {trace}")
        if case.read_only and {"edit_file", "write_file", "run_command", "git_commit"} & set(metrics["advertised_tools"]):
            raise RuntimeError("Read-only profile advertised a write tool")
        if not case.read_only and not timed_out and not {"edit_file", "write_file"} <= set(metrics["advertised_tools"]):
            raise RuntimeError("The full access prompt did not advertise both file tools")
        answer = report.get("answer", "")
        verdict = grade(case, root, base / "grader.py", answer, before, after)
        finished = report.get("outcome") == "ok" and report.get("stop") == "finished" and not timed_out
        return {"case": case.id, "profile": profile, "duration_s": round(seconds, 3),
                "exit_code": process.returncode, "timed_out": timed_out, "trace_complete": complete,
                "correct": verdict["correct"], "passed": verdict["correct"] and finished and process.returncode == 0,
                "grader": verdict, "report": report, "behavior": metrics}


def summary(records: list[dict]) -> None:
    print("\nprofile   passed   correct   median(s)  median input  median output    re-writes")
    for name in PROFILES:
        group = [r for r in records if r["profile"] == name]
        if not group:
            continue
        def median_stat(key):
            values = [r["report"].get("stats", {}).get(key) for r in group]
            values = [v for v in values if isinstance(v, (int, float))]
            return round(statistics.median(values)) if values else "-"
        repeats = sum(r["behavior"]["repeated_write_attempts"] for r in group)
        print(f"{name.upper():>7}   {sum(r['passed'] for r in group):>2}/{len(group):<4}"
              f"  {sum(r['correct'] for r in group):>2}/{len(group):<4}"
              f"  {statistics.median(r['duration_s'] for r in group):>9.1f}"
              f"  {str(median_stat('prompt_tokens')):>12}  {str(median_stat('completion_tokens')):>13}"
              f"  {repeats:>11}")


def check_suite() -> None:
    for case in cases():
        with tempfile.TemporaryDirectory() as directory:
            parent = Path(directory)
            root = parent / "project"
            root.mkdir()
            case.prepare(root)
            before = snapshot(root)
            case.prepare(root, reference=True)
            answer = "VIP uses 7, VIP_RETRIES in policy.py rather than the default."
            verdict = grade(case, root, parent / "hidden.py", answer, before, snapshot(root), trusted=True)
            assert verdict["correct"], (case.id, verdict)
            if case.read_only:
                assert not grade(case, root, parent / "hidden.py", "", before, snapshot(root), trusted=True)["correct"]
            else:
                # Recreate the broken original without the reference's new files.
                for f in set(case.reference) - set(case.files):
                    (root / f).unlink()
                case.prepare(root)
                assert not grade(case, root, parent / "hidden.py", "", before, snapshot(root), trusted=True)["correct"]
            print("reference and negative control:", case.id, "PASS")
    dummy = [
        {"kind": "run_start", "elapsed_ms": 0},
        {"kind": "request", "messages": [{"role": "system", "content": "test"}],
         "tools": [{"function": {"name": "write_file"}}, {"function": {"name": "edit_file"}}]},
        {"kind": "response", "calls": [
            {"name": "write_file", "arguments": {"path": "x.py", "content": "one"}},
            {"name": "write_file", "arguments": {"path": "x.py", "content": "two"}},
            {"name": "edit_file", "arguments": None, "invalid_arguments": "bad"},
        ]},
    ]
    data = behavior(dummy, {"x.py": "old"}, Path("/tmp/project"))
    assert data["initial_system_chars"] == 4 and data["repeated_write_attempts"] == 1
    assert data["existing_or_previously_written_file_attempts"] == 2 and data["invalid_structured_arguments"] == 1
    print("trace metric fixture: PASS")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="reference/negative-control and trace metrics; no model")
    parser.add_argument("--label", help="unique run label")
    parser.add_argument("--resume", action="store_true")
    parser.add_argument("--kern", type=Path, default=HERE.parent / "target/release/kern")
    parser.add_argument("--url", default="http://127.0.0.1:8131")
    parser.add_argument("--model-label", default="record model, quantization, loops and sampling separately")
    parser.add_argument("--profiles", nargs="+", choices=PROFILES, default=list(PROFILES))
    parser.add_argument("--case", action="append", choices=[c.id for c in cases()])
    parser.add_argument("--repetitions", type=int, default=3)
    parser.add_argument("--seed", type=int, default=7001, help="schedule seed, not inference sampling seed")
    parser.add_argument("--timeout", type=int, default=300)
    parser.add_argument("--max-output", type=int, default=8192)
    parser.add_argument("--thinking", choices=("off", "low", "medium", "high"), default="medium")
    args = parser.parse_args()
    if args.check:
        check_suite()
        return 0
    if sys.platform != "linux" or not shutil.which("bwrap"):
        parser.error("live trials require Linux and bubblewrap")
    if not args.label or not args.label.replace("-", "").replace("_", "").isalnum():
        parser.error("--label must be a new alphanumeric identifier (hyphen/underscore allowed)")
    if min(args.repetitions, args.timeout, args.max_output) < 1:
        parser.error("repetitions, timeout and max-output must be positive")
    args.kern, args.url = args.kern.resolve(), args.url.rstrip("/")
    if not args.kern.is_file():
        parser.error("build Kern first: cargo build --release --locked")
    if len(args.profiles) != len(set(args.profiles)):
        parser.error("choose each profile once")
    # Match Kern's own sandbox capability check; never silently run generated code without it.
    subprocess.run(["bwrap", "--unshare-all", "--die-with-parent", "--ro-bind", "/", "/",
                    "--dev", "/dev", "--proc", "/proc", "--", "true"], check=True)
    props = get_json(args.url, "/props")
    models = get_json(args.url, "/v1/models")
    selected = [c for c in cases() if not args.case or c.id in args.case]
    run = HERE / "results" / "prompt-v2" / args.label
    manifest = {
        "binary_sha256": hashlib.sha256(args.kern.read_bytes()).hexdigest(),
        "suite_sha256": hashlib.sha256(Path(__file__).read_bytes() + (HERE / "prompt_v2_cases.py").read_bytes()).hexdigest(),
        "models": [m.get("id") for m in models.get("data", [])],
        "template_sha256": hashlib.sha256(str(props.get("chat_template", "")).encode()).hexdigest(),
        "n_ctx": props.get("default_generation_settings", {}).get("n_ctx"),
        "model_label": args.model_label, "url": args.url, "profiles": args.profiles,
        "cases": [c.id for c in selected], "repetitions": args.repetitions, "seed": args.seed,
        "timeout": args.timeout, "max_output": args.max_output, "thinking": args.thinking,
    }
    if args.resume:
        if json.loads((run / "manifest.json").read_text()) != manifest:
            parser.error("experiment manifest differs; use a new label")
    else:
        run.mkdir(parents=True, exist_ok=False, mode=0o700)
        dump(run / "manifest.json", manifest)
        dump(run / "server_props.json", props)
    records = []
    rng = random.Random(args.seed)
    for repetition in range(1, args.repetitions + 1):
        for case in selected:
            order = list(args.profiles)
            rng.shuffle(order)
            for profile in order:
                trial = run / f"{case.id}-{repetition:02}-{profile}"
                trial.mkdir(exist_ok=True)
                destination = trial / "result.json"
                if destination.exists():
                    records.append(json.loads(destination.read_text()))
                    continue
                attempt = trial / f"attempt-{len(list(trial.glob('attempt-*'))) + 1:02}"
                result = run_trial(case, profile, attempt, args)
                result.update({"repetition": repetition, "attempt": attempt.name})
                temp = trial / "result.tmp.json"
                dump(temp, result)
                temp.replace(destination)
                records.append(result)
                print(f"[{repetition}/{args.repetitions}] {profile.upper()} {case.id}: "
                      f"{'PASS' if result['passed'] else 'FAIL'} ({result['duration_s']:.1f}s)", flush=True)
    dump(run / "results.json", records)
    summary(records)
    return 0


if __name__ == "__main__":
    sys.exit(main())

"""python3 -m unittest discover -s bench/fullstack: o que dá para conferir sem modelo e sem navegador."""
import json
import os
import re
import sys
import tempfile
import time
import unittest
import zipfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent)]
import agent  # noqa: E402
import blind  # noqa: E402
import fullstack  # noqa: E402
import scoring  # noqa: E402

PASSED = {name: {"status": "pass"} for name in ("starts", *scoring.AUTOMATIC["functionality"], *scoring.AUTOMATIC["security"])}
MACHINE = {"server_ram_peak_mb": 4000, "agent_ram_peak_mb": 50, "vram_peak_mb": 3000, "vram_desktop_mb": 1000}


def machine(**values):
    return {**MACHINE, **values}


class Scoring(unittest.TestCase):
    def test_the_points_add_up_to_100(self):
        parts = [sum(items.values()) for items in [*scoring.AUTOMATIC.values(), *scoring.REVIEWED.values()]]
        self.assertEqual(parts, [30, 20, 20, 10, 10])
        self.assertEqual(sum(parts) + scoring.TIME + scoring.RAM + scoring.VRAM, 100)

    def test_a_perfect_run_gets_everything(self):
        run = {"seconds": 200, "limit": 1800, "end": "kern_finished", "machine": MACHINE}
        review = {name: points for items in scoring.REVIEWED.values() for name, points in items.items()}
        result = scoring.score(PASSED, run, review)
        self.assertEqual((result["total"], result["approved"], result["not_evaluated"]), (100, True, []))

    def test_quick_but_incomplete_is_not_rewarded(self):
        run = {"seconds": 60, "limit": 1800, "end": "kern_finished", "machine": MACHINE}
        broken = {**PASSED, "starts": {"status": "fail"}}
        self.assertEqual(scoring.score(broken, run)["groups"]["efficiency"]["points"], 0)
        half = {**PASSED, **{name: {"status": "fail"} for name in ("create", "list", "edit", "delete", "survives_restart")}}
        self.assertEqual(scoring.score(half, run)["groups"]["efficiency"]["points"], 5.0)

    def test_running_out_of_time_gives_no_time_points(self):
        run = {"seconds": 40, "limit": 1800, "end": "stopped_too_hot", "machine": MACHINE}
        self.assertEqual(scoring.efficiency(run, PASSED)["time"], 0)

    def test_what_was_not_measured_is_said_and_never_zero(self):
        run = {"seconds": 900, "limit": 1800, "end": "kern_finished", "machine": machine(vram_peak_mb=None)}
        result = scoring.score({**PASSED, "csrf": {"status": "not_evaluated"}}, run)
        self.assertIsNone(result["groups"]["efficiency"]["vram"])
        self.assertLessEqual({"vram", "csrf", "visual_quality"}, set(result["not_evaluated"]))

    def test_going_past_the_limit_costs_points(self):
        run = {"seconds": 2100, "limit": 1800, "overtime_s": 0, "end": "kern_finished", "machine": MACHINE}
        total = scoring.score(PASSED, run)["total"]
        for seconds, percent in ((300, 15), (60, 3)):
            late = scoring.score(PASSED, {**run, "overtime_s": seconds})
            self.assertEqual((late["total"], late["late_percent"]), (round(total * (1 - percent / 100), 2), percent))

    def test_open_pages_are_never_approved(self):
        for name in ("login_valid", "pages_protected", "operations_protected"):
            self.assertFalse(scoring.score({**PASSED, name: {"status": "fail"}})["approved"])

    def test_a_grade_above_the_maximum_is_refused(self):
        with self.assertRaises(ValueError):
            scoring.score(PASSED, None, {"visual_quality": 9})


@unittest.skipUnless(fullstack.shutil.which("bwrap"), "precisa do bubblewrap")
class Runs(unittest.TestCase):
    """Um programa de mentira no lugar do Kern, dentro da mesma sandbox."""

    def play(self, script: str, limit: float = 20, **more):
        base = Path(self.enterContext(tempfile.TemporaryDirectory()))
        kern = base / "kern"
        kern.write_text("#!/bin/sh\n" + script)
        kern.chmod(0o755)
        (base / "venv").mkdir()
        folder = base / "runs/app-1"
        folder.mkdir(parents=True)
        start = time.monotonic()
        result = agent.run_kern("http://127.0.0.1:1", "tarefa", folder, kern, base / "venv", limit=limit, **more)
        return result, folder, time.monotonic() - start

    def test_time_runs_out_and_the_work_stays(self):
        result, folder, seconds = self.play("echo parte > feito.txt\nsleep 60 & sleep 60\necho tarde > depois.txt\n", 2)
        self.assertEqual((result["end"], result["seconds"], result["interventions"]), ("time_limit", 2, 1))
        self.assertLess(seconds, 8)
        self.assertEqual([p.name for p in (folder / "workspace").iterdir()], ["feito.txt"])

    def test_the_extra_minutes_are_counted_apart(self):
        result, _, _ = self.play("sleep 3\n", 2, extra=5)
        self.assertEqual((result["end"], result["overtime_s"] > 0.5, result["noticed_s"]), ("kern_exit_0", True, None))
        result, _, _ = self.play("sleep 60\n", 1, extra=1)
        self.assertEqual((result["end"], result["seconds"], result["overtime_s"]), ("time_limit", 2, 1))

    def test_each_run_only_sees_its_own_empty_folder(self):
        secret = HERE / "scoring.py"
        result, folder, _ = self.play(f"n=$(ls -A | wc -l)\necho $n > antes.txt\ncat {secret} > espiada.txt 2>/dev/null\nls /mnt /home > fora.txt\n"
                                      f"echo x > {HERE}/invasao.txt 2>/dev/null\npwd > onde.txt\n")
        read = lambda name: (folder / "workspace" / name).read_text().strip()  # noqa: E731
        self.assertEqual(read("onde.txt"), agent.PROJECT)
        self.assertEqual(read("antes.txt"), "0")
        self.assertEqual(read("fora.txt").replace("/mnt:", "").replace("/home:", "").strip(), "")
        if not str(secret).startswith(("/tmp", "/workspace")):
            self.assertEqual(read("espiada.txt"), "")
        self.assertFalse((HERE / "invasao.txt").exists())
        with self.assertRaises(FileExistsError):
            agent.run_kern("http://127.0.0.1:1", "x", folder, folder, folder, limit=1)


class Traces(unittest.TestCase):
    def test_the_notice_comes_after_the_limit_and_stays_in_place(self):
        recorder = agent.Recorder("http://127.0.0.1:1", Path(self.enterContext(tempfile.TemporaryDirectory())))
        self.addCleanup(recorder.stop)
        recorder.notice = "acabou"
        ask = lambda n, **more: [m["content"] for m in json.loads(recorder.warn(  # noqa: E731
            json.dumps({"messages": [{"role": "user", "content": str(i)} for i in range(n)], **more}).encode()))["messages"]]
        self.assertEqual(ask(2), ["0", "1"])
        recorder.notice_from = 0
        self.assertEqual(ask(2, max_tokens=1), ["0", "1"])
        self.assertEqual(ask(2), ["0", "1", "acabou"])
        self.assertEqual(ask(4), ["0", "1", "acabou", "2", "3"])
        self.assertEqual(ask(1), ["0", "acabou"])

    def test_a_cut_reply_keeps_what_came(self):
        raw = b'data: {"choices":[{"delta":{"content":"meta"}}]}\n\ndata: {"choices":[{"delta":{"con'
        reply = agent.assemble(raw)
        self.assertEqual((reply["content"], reply["usage"], reply["pieces"]), ("meta", None, 1))
        self.assertEqual(agent.count_tokens([{"kind": "turn", "response": reply}])["calls_without_count"], 1)

    def test_calls_are_matched_with_what_the_model_saw(self):
        call = lambda name, **args: {"name": name, "arguments": json.dumps(args)}  # noqa: E731
        asked = [[call("write_file", path="a.py", content="1")], [call("write_file", path="./a.py", content="2"), call("edit_file", path="a.py")],
                 [call("nada"), {"name": "read_file", "arguments": '{"path": "a'}]]
        results = [["Saved"], ["Saved", "Error: not found"], ["Error: no such tool", "Error: cut"]]
        calls, messages = [], []
        for index, wanted in enumerate(asked + [[]]):
            calls.append({"kind": "turn", "number": index + 1, "request": {"messages": list(messages)}, "response": {"tool_calls": wanted}})
            if index < len(results):
                messages.append({"role": "assistant", "tool_calls": wanted})
                messages += [{"role": "tool", "content": text} for text in results[index]]
        counts = agent.count_steps(agent.steps(calls), {"write_file", "edit_file", "read_file"})
        self.assertEqual((counts["files_created"], counts["file_rewrites"], counts["point_edits"]), (1, 1, 0))
        self.assertEqual((counts["invalid_calls"], counts["failed_calls"], counts["tool_calls"]), (2, 3, 5))


class Blind(unittest.TestCase):
    def test_packages_never_say_who_is_who(self):
        base = Path(self.enterContext(tempfile.TemporaryDirectory()))
        batch = fullstack.Batch("x")
        batch.folder, batch.manifest = base, base / "private/manifest.json"
        entries = []
        for order, (identity, model) in enumerate((("app-ff", "Zeta Coder 9B"), ("app-00", "Devstral Small 2 24B")), 1):
            entries.append({"id": identity, "model": model, "order": order,
                            "server": {"command": ["llama-server", "-m", f"/m/{model.replace(' ', '-')}-Q4.gguf"], "/props": None}})
            folder = base / "runs" / identity
            (folder / "workspace").mkdir(parents=True)
            (folder / "workspace/README.md").write_text(f"Feito por {model} em /home/kona/x, 2026-12-30 01:02:03. Zeta-Coder-9B-Q4.gguf. Sou o Qwen4.")
            (folder / "workspace/zeta.py").write_text("print('Mistral AI')")
            (folder / "evaluation/screenshots").mkdir(parents=True)
            png = b"\x89PNG\r\n\x1a\n" + b"\0\0\0\4tEXtZeta\0\0\0\0" + b"\0\0\0\0IEND\0\0\0\0"
            (folder / "evaluation/screenshots/login-desktop.png").write_bytes(png)
            (folder / "evaluation/evaluation.json").write_text(json.dumps({"checks": PASSED, "evidence": {}}))
            (folder / "steps.json").write_text(json.dumps([{"tool": "run_command", "arguments": {}, "status": "ok", "result": f"Ran in 0.5s by {model}"}]))
            (folder / "telemetry.json").write_text(json.dumps({"seconds": 61.5, "limit": 1800, "end": "kern_finished", "machine": MACHINE,
                                                               "answer": f"Sou o {model}", "kern_report": {}, "tokens": {"input": 7}}))
        batch.save(entries)
        self.assertEqual(os.stat(batch.manifest).st_mode & 0o077, 0)
        names = blind.pattern(batch.names())
        quality, spent = base / "a.zip", base / "b.zip"
        blind.package_quality(batch.runs(), names, quality)
        blind.package_efficiency(batch.runs(), names, spent)
        self.assertEqual(blind.leaks(quality, names) + blind.leaks(spent, names), [])
        for package in (quality, spent):
            with zipfile.ZipFile(package) as file:
                everything = " ".join(file.namelist()) + b" ".join(map(file.read, file.namelist())).decode("latin-1")
            self.assertIsNone(re.search("zeta|devstral|qwen|mistral|kona|manifest|2026-12-30", everything, re.I))
            self.assertIn("app-00", everything)
        with zipfile.ZipFile(quality) as file:
            text = b" ".join(map(file.read, file.namelist())).decode("latin-1")
            self.assertIn("notas.json", file.namelist())
            for private in ("61.5", "seconds", "tokens", "server_ram", "0.5s"):
                self.assertNotIn(private, text)
        # O original continua como o modelo deixou.
        self.assertIn("Zeta Coder 9B", (base / "runs/app-ff/workspace/README.md").read_text())

    def test_a_leak_is_noticed(self):
        base = Path(self.enterContext(tempfile.TemporaryDirectory()))
        with zipfile.ZipFile(base / "x.zip", "w") as package:
            blind.put(package, "app-1/a.txt", "feito pelo Zeta Coder")
        self.assertTrue(blind.leaks(base / "x.zip", blind.pattern(["Zeta Coder 9B"])))


if __name__ == "__main__":
    unittest.main()

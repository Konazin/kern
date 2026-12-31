"""python3 -m unittest discover -s bench/inventory: o que dá para conferir sem modelo, sem Maven e sem a parte privada."""
import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import audit  # noqa: E402
import export  # noqa: E402
import place  # noqa: E402
import runner  # noqa: E402
import scoring  # noqa: E402

PASSED = {name: {"status": "pass"} for name in ("compiles", "starts", *scoring.POINTS)}
RUN = {"end": "kern_finished", "overtime_s": 0, "human_interventions": 0, "verified_last_change": True, "seconds": 600, "energy_wh": 10,
       "tokens": {"input_read": 1000, "output": 1000}, "machine": {"server_ram_peak_mb": 4000, "vram_peak_mb": 3000, "vram_desktop_mb": 1000, "agent_ram_peak_mb": 500}}
FULL = {name: points for items in scoring.REVIEWED.values() for name, points in items.items()}


class Scoring(unittest.TestCase):
    def test_the_points_are_the_ones_of_the_specification(self):
        groups = scoring.automatic(PASSED)
        self.assertEqual([group["points"] for group in groups.values()], [30, 25, 15])
        self.assertEqual([[part["of"] for part in group["parts"].values()] for group in groups.values()], [[8, 8, 7, 7], [10, 5, 5, 5], [7, 5, 3]])
        self.assertEqual([sum(items.values()) for items in scoring.REVIEWED.values()] + [sum(scoring.AUTONOMY.values())], [15, 10, 5])
        self.assertEqual(scoring.score(PASSED, RUN, FULL)["total"], 100)

    def test_the_rubric_explains_every_point(self):
        text = (place.HERE / "RUBRICA.md").read_text()
        for name, points in scoring.POINTS.items():
            self.assertIn(f"`{name}` | {points} |", text)
        for name in (*FULL, *scoring.AUTONOMY):
            self.assertIn(f"`{name}`", text)

    def test_late_minutes_cost_and_both_grades_are_kept(self):
        result = scoring.score(PASSED, {**RUN, "overtime_s": 300}, FULL)
        self.assertEqual((result["raw"], result["late_percent"], result["total"]), (98, 15, 83.3))

    def test_what_was_not_verified_is_pending_and_not_a_mistake(self):
        result = scoring.score({**PASSED, "race_oversell": {"status": "not_evaluated"}}, {**RUN, "verified_last_change": None})
        self.assertEqual(result["automatic"], 66)
        self.assertLessEqual({"race_oversell", "verified_last_change", "coherence"}, set(result["not_evaluated"]))

    def test_giving_the_project_back_is_not_autonomy(self):
        run = {**RUN, "initial_fingerprint": "x", "delivered_fingerprint": "x"}
        self.assertEqual(scoring.score(PASSED, run)["groups"]["F_autonomy"]["points"], 0)

    def test_a_grade_above_the_maximum_is_refused(self):
        with self.assertRaises(ValueError):
            scoring.score(PASSED, RUN, {"coherence": 6})

    def test_doing_nothing_fast_is_not_efficient(self):
        table = scoring.efficiency({"a": RUN, "b": {**RUN, "seconds": 5}, "c": {**RUN, "seconds": 1200, "energy_wh": None}}, {"a": 20, "b": 0, "c": 30})
        self.assertEqual((table["a"]["index"], table["b"]["index"], table["c"]["relative"]["seconds"]), (100, None, 50))
        self.assertIsNone(table["c"]["relative"]["energy_wh"])

    def test_the_frontier_drops_who_loses_in_both(self):
        self.assertEqual(scoring.frontier({"a": 90, "b": 80, "c": 70}, {"a": 50, "b": 40, "c": 90}), ["a", "c"])


class Snapshots(unittest.TestCase):
    def setUp(self):
        self.folder = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.work = self.folder / "work"
        runner.prepare(self.work)

    def test_every_model_starts_from_the_same_project(self):
        self.assertEqual(place.fingerprint(self.work), place.fingerprint(place.PROJECT))

    def test_a_quiet_project_is_copied_without_what_was_built(self):
        (self.work / "target").mkdir()
        (self.work / "target/x.class").write_text("x")
        taken = runner.snapshot(self.work, self.folder / "copy")
        self.assertEqual(taken["status"], "ok")
        self.assertEqual({"target", ".git"} & {path.name for path in (self.folder / "copy").iterdir()}, set())

    def test_a_project_that_never_stops_changing_is_marked(self):
        copy, sizes = place.copy_project, iter(range(1, 9))

        def copy_while_someone_writes(source, target):
            copy(source, target)
            (source / "pom.xml").write_text("x" * next(sizes))
        with mock.patch.object(place, "copy_project", copy_while_someone_writes):
            taken = runner.snapshot(self.work, self.folder / "copy")
        self.assertEqual(taken["status"], "inconsistent")
        self.assertNotIn("fingerprint", taken)


class Measures(unittest.TestCase):
    def test_time_is_split_between_model_and_tools(self):
        timings = {"prompt_ms": 2000, "predicted_ms": 3000}
        calls = [{"start": 0, "end": 6, "response": {"timings": timings}}, {"start": 16, "end": 22, "response": {"timings": timings}}]
        builds = [{"goal": "maven-compiler-plugin:compile", "ms": 1500, "result": "ok"}, {"goal": "maven-surefire-plugin:test", "ms": 4000, "result": "failed"}]
        found = runner.times(calls, builds, 25)
        self.assertEqual((found["inference_s"], found["tools_wait_s"], found["compile_s"], found["tests_s"], found["failed_test_runs"]), (10, 13, 1.5, 4, 1))

    def test_energy_is_summed_and_missing_sensors_stay_empty(self):
        samples = [{"second": second, "gpu_w": 60, "cpu_w": None} for second in range(0, 3601, 60)]
        self.assertEqual(runner.energy(samples), {"energy_wh": 60, "energy_gpu_wh": 60, "energy_cpu_wh": None})

    def test_the_csv_reads_back(self):
        with tempfile.TemporaryDirectory() as folder:
            export.write_csv([{"a": 1.5, "b": None}, {"a": 2, "c": "x"}], Path(folder, "t.csv"))
            self.assertEqual(Path(folder, "t.csv").read_text().splitlines(), ["a,b,c", "1.5,N/A,", "2,,x"])


class Blind(unittest.TestCase):
    def test_the_real_names_go_away_and_the_project_stays_whole(self):
        models = json.loads((place.HERE / "modelos.json").read_text())
        names = export.pattern([name for model in models for name in (model["name"], model["file"], *model["aliases"])])
        for model in models:
            brand = model["name"].split()[0]
            for text in (model["name"], model["file"], f"I am {brand}."):
                self.assertNotIn(brand, names.sub("", text))
        for path in [*place.PROJECT.rglob("*"), place.HERE / "RUBRICA.md"]:
            if path.is_file():
                self.assertIsNone(names.search(path.read_text()), path)
        self.assertIsNone(names.search(export.GUIDE))


class Audit(unittest.TestCase):
    def test_causes_start_empty_and_survive_a_new_listing(self):
        with tempfile.TemporaryDirectory() as name:
            folder = Path(name)
            (folder / "run/trace").mkdir(parents=True)
            (folder / "run/telemetry.json").write_text(json.dumps({"end": "time_limit", "seconds": 2100}))
            step = {"turn": 1, "tool": "run_command", "arguments": {"command": "curl x"}, "valid": True, "result": "no", "status": "denied"}
            (folder / "run/steps.json").write_text(json.dumps([step]))
            target = folder / "auditoria.csv"
            self.assertEqual(audit.write({"inv-1": folder / "run"}, target), 2)
            self.assertEqual({row["cause"] for row in audit.read(target)}, {""})
            target.write_text(target.read_text().replace(",,\n", ",harness,\n").replace(",,\r\n", ",harness,\r\n"))
            audit.write({"inv-1": folder / "run"}, target)
            self.assertEqual(audit.summary(target)["inv-1"]["por causa"], {"harness": 2})


if __name__ == "__main__":
    unittest.main()

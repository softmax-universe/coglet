"""Offline unit tests for .repopt/steering_eval.py."""
from __future__ import annotations

import datetime
import importlib.util
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
import unittest.mock

REPO_ROOT = Path(__file__).resolve().parents[3]
EVAL_PATH = REPO_ROOT / ".repopt" / "steering_eval.py"


def _load_eval():
    spec = importlib.util.spec_from_file_location("coglet_steering_eval", EVAL_PATH)
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


class RepoptSteeringEvalTest(unittest.TestCase):
    def test_live_repo_json_and_probe_metric_cli(self) -> None:
        head_sha = subprocess.check_output(
            ["git", "-C", str(REPO_ROOT), "rev-parse", "HEAD"], text=True
        ).strip()
        json_out = subprocess.check_output(
            [sys.executable, str(EVAL_PATH), "--json"], cwd=str(REPO_ROOT), text=True
        )
        payload = json.loads(json_out)
        self.assertEqual(payload["evaluator"], "quarantine_and_hygiene_v1")
        self.assertEqual(payload["tested_sha"], head_sha)
        self.assertEqual(len(payload["observations"]), 4)
        self.assertTrue(payload["observations"][3]["receipt"]["negative_control_verified"])

        probe_out = subprocess.check_output(
            [sys.executable, str(EVAL_PATH), "--probe-metric"], cwd=str(REPO_ROOT), text=True
        ).strip()
        self.assertTrue(probe_out.startswith("METRIC="), probe_out)
        self.assertGreaterEqual(int(probe_out.split("=", 1)[1]), 0)

    def test_quarantine_debt_transitions_and_zero_debt_pass(self) -> None:
        mod = _load_eval()
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            (root / "ci").mkdir(parents=True)
            (root / "scripts" / "ci").mkdir(parents=True)
            shutil.copy2(REPO_ROOT / "scripts" / "ci" / "quarantine.py", root / "scripts" / "ci" / "quarantine.py")
            (root / ".repopt").mkdir(parents=True)
            (root / "docs" / "specs" / "active").mkdir(parents=True)
            quiz_lines = [
                json.dumps({"id": f"q{i}", "question": f"Q{i}?", "answer_rubric": f"A{i}"})
                for i in range(8)
            ]
            (root / ".repopt" / "pop-quiz.jsonl").write_text("\n".join(quiz_lines) + "\n", encoding="utf-8")

            # Zero quarantine entries -> all transitions & compound pass, debt == 0.
            (root / "ci" / "quarantine.toml").write_text("", encoding="utf-8")
            clean = mod.evaluate_repo(root, today=datetime.date(2026, 12, 18))
            self.assertTrue(clean["passed"])
            self.assertEqual(clean["debt_score"], 0)
            self.assertEqual(clean["observations"][2]["outcome"], "pass")

            # One fresh quarantined entry -> transition 0 & 1 pass, transition 2 fails, debt == 1.
            (root / "ci" / "quarantine.toml").write_text(
                '[[rust]]\nid = "mod::flaky"\ncard = "t_0123456789abcdef"\nsince = 2026-12-15\nreason = "timing"\n',
                encoding="utf-8",
            )
            with_debt = mod.evaluate_repo(root, today=datetime.date(2026, 12, 18))
            self.assertFalse(with_debt["passed"])
            self.assertEqual(with_debt["debt_score"], 1)
            self.assertEqual(with_debt["observations"][0]["outcome"], "pass")
            self.assertEqual(with_debt["observations"][1]["outcome"], "pass")
            self.assertEqual(with_debt["observations"][2]["outcome"], "fail")

    def test_broken_quarantine_module_marks_instrumentation_unverified_and_fails_probe(self) -> None:
        mod = _load_eval()
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            (root / "ci").mkdir(parents=True)
            (root / "scripts" / "ci").mkdir(parents=True)
            (root / ".repopt").mkdir(parents=True)
            (root / "docs" / "specs" / "active").mkdir(parents=True)
            (root / "ci" / "quarantine.toml").write_text("", encoding="utf-8")
            (root / "scripts" / "ci" / "quarantine.py").write_text(
                "def load(path):\n    raise RuntimeError('corrupt loader')\n",
                encoding="utf-8",
            )
            res = mod.evaluate_repo(root, today=datetime.date(2026, 12, 18))
            self.assertFalse(res["negative_control_verified"])
            self.assertFalse(res["quarantine_valid"])
            self.assertFalse(res["observations"][0]["instrumentation_verified"])
            self.assertFalse(res["observations"][2]["instrumentation_verified"])
            self.assertEqual(res["observations"][0]["outcome"], "fail")
            self.assertEqual(res["observations"][2]["outcome"], "fail")
            with unittest.mock.patch.object(mod, "ROOT", root):
                self.assertEqual(mod.main(["--probe-metric"]), 1)

            # Missing scripts/ci/quarantine.py must also fail closed rather than falling back to REPO_ROOT.
            (root / "scripts" / "ci" / "quarantine.py").unlink()
            missing_res = mod.evaluate_repo(root, today=datetime.date(2026, 12, 18))
            self.assertFalse(missing_res["negative_control_verified"])
            self.assertFalse(missing_res["quarantine_valid"])
            self.assertFalse(missing_res["observations"][0]["instrumentation_verified"])
            with unittest.mock.patch.object(mod, "ROOT", root):
                self.assertEqual(mod.main(["--probe-metric"]), 1)


if __name__ == "__main__":
    unittest.main()

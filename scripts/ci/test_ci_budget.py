#!/usr/bin/env python3
"""Contract tests enforcing the <60s CI budget on all fast Linux PR workflows."""
from pathlib import Path
import re
import unittest

import check_ci_budget as budget

ROOT = Path(__file__).resolve().parents[2]

FAST_LINUX_JOBS = (
    ("rust.yml", "rust"),
    ("conformance.yml", "conformance"),
    ("conformance.yml", "swift-codegen"),
    ("python.yml", "python"),
    ("go.yml", "go"),
    ("apple-check.yml", "apple-check"),
    ("docs.yml", "docs"),
)


def parse_jobs(workflow_name: str) -> dict[str, str]:
    text = (ROOT / ".github/workflows" / workflow_name).read_text()
    return dict(
        re.findall(
            r"^  ([\w-]+):\n((?:^ {4}.*\n|^\n)*)",
            text.split("\njobs:\n", 1)[1],
            re.M,
        )
    )


class CiBudgetTests(unittest.TestCase):
    def test_warm_budget_enforces_60s_hard_limit(self):
        ok, elapsed, limit, _ = budget.check_budget("rust", 1000.0, 1054.0, budget_s=60)
        self.assertTrue(ok)
        self.assertEqual((elapsed, limit), (54, 60))

        ok, elapsed, limit, msg = budget.check_budget("rust", 1000.0, 1061.0, budget_s=60)
        self.assertFalse(ok)
        self.assertEqual((elapsed, limit), (61, 60))
        self.assertIn("::error::", msg)

    def test_cold_seed_allows_bounded_cap_with_warning(self):
        ok, _, _, msg = budget.check_budget(
            "rust", 1000.0, 1085.0, budget_s=60, cold_budget_s=120, is_cold=True
        )
        self.assertTrue(ok)
        self.assertIn("::warning::", msg)

        ok, _, _, msg = budget.check_budget(
            "rust", 1000.0, 1125.0, budget_s=60, cold_budget_s=120, is_cold=True
        )
        self.assertFalse(ok)
        self.assertIn("::error::", msg)

    def test_every_fast_linux_pr_job_enforces_60s_budget_and_tight_timeout(self):
        for wf_name, job_name in FAST_LINUX_JOBS:
            with self.subTest(workflow=wf_name, job=job_name):
                job = parse_jobs(wf_name)[job_name]
                self.assertIn("CI_JOB_START_EPOCH", job)
                self.assertIn(f"check_ci_budget.py --job {job_name} --budget 60", job)
                m = re.search(r"^\s+timeout-minutes:\s*(\d+)\s*$", job, re.M)
                self.assertIsNotNone(m, f"missing timeout-minutes in {wf_name}:{job_name}")
                self.assertLessEqual(
                    int(m.group(1)),
                    3,
                    f"{wf_name}:{job_name} timeout-minutes must stay <= 3 for fast PR gate",
                )


if __name__ == "__main__":
    unittest.main()

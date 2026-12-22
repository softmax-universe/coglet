#!/usr/bin/env python3
"""Contract tests: every pull request and merge queue job finishes within 60s."""
from pathlib import Path
import re
import unittest

import check_ci_budget as budget

ROOT = Path(__file__).resolve().parents[2]

# Release qualification that runs only when a pull request edits that release
# path. Everything else on a pull request or merge group must fit the budget.
# Do not add to this list: move slow work to main, a label or a dispatch.
EXEMPT_WORKFLOWS = {"apple-runtime-release.yml", "home-runtime.yml", "release.yml"}
# The only jobs with a cold allowance. It applies solely when the pinned
# toolchain is not cached, which happens when a change edits rust-toolchain.toml.
COLD_TOOLCHAIN_JOBS = {"rust", "apple-check"}


def triggers(workflow_name: str) -> dict[str, str]:
    text = (ROOT / ".github/workflows" / workflow_name).read_text()
    block = re.search(r"^on:\n((?:^[ #].*\n|^\n)*)", text, re.M)
    assert block is not None, f"unsupported `on:` form in {workflow_name}"
    return dict(re.findall(r"^  ([\w-]+):(.*\n(?:^ {3,}.*\n|^\n)*)", block[1], re.M))


def runs_on_every_change(workflow_name: str) -> bool:
    on = triggers(workflow_name)
    if "merge_group" in on:
        return True
    return "pull_request" in on and "types: [labeled]" not in on["pull_request"]


def budgeted_jobs() -> list[tuple[str, str, str]]:
    found = []
    for path in sorted((ROOT / ".github/workflows").glob("*.yml")):
        if path.name in EXEMPT_WORKFLOWS or not runs_on_every_change(path.name):
            continue
        jobs = parse_jobs(path.name)
        push_only = {name for name, job in jobs.items()
                     if re.search(r"^    if: github\.event_name == 'push'", job, re.M)}
        found += [(path.name, name, job) for name, job in jobs.items() if name not in push_only]
    return found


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

    def test_every_pull_request_and_queue_job_enforces_the_60s_budget(self):
        jobs = budgeted_jobs()
        self.assertEqual({name for _, name, _ in jobs}, {
            "rust", "conformance", "swift-codegen", "python", "go", "apple-check",
            "docs", "softmax-mac-gate",
        })
        for wf_name, job_name, job in jobs:
            with self.subTest(workflow=wf_name, job=job_name):
                self.assertIn("runs-on: ubuntu-24.04", job)
                self.assertIn("CI_JOB_START_EPOCH", job)
                self.assertRegex(job, rf"check_ci_budget\.py --job {job_name} --budget 60\b")
                self.assertNotIn("continue-on-error", job)
                timeout = re.search(r"^    timeout-minutes:\s*(\d+)\s*$", job, re.M)
                self.assertIsNotNone(timeout, f"missing timeout-minutes in {wf_name}:{job_name}")
                self.assertLessEqual(int(timeout[1]), 3)
                if job_name in COLD_TOOLCHAIN_JOBS:
                    self.assertIn("steps.toolchain.outputs.cache-hit != 'true'", job)
                else:
                    self.assertNotIn("--cold-budget", job)

    def test_exempt_workflows_run_only_for_their_own_paths(self):
        for name in EXEMPT_WORKFLOWS:
            with self.subTest(workflow=name):
                on = triggers(name)
                self.assertIn("paths:", on["pull_request"])
                self.assertNotIn("merge_group", on)

    def test_main_seeds_the_caches_pull_requests_restore(self):
        seed = parse_jobs("ci-cache.yml")
        for name in ("rust", "apple-check"):
            with self.subTest(job=name):
                check = parse_jobs(f"{name}.yml")[name]
                for job in (check, seed[name]):
                    self.assertIn(f"shared-key: pr-{name}\n", job)
                    self.assertIn("key: rust-toolchain-v1-", job)
                self.assertIn("save-if: false", check)
                self.assertNotIn("save-if", seed[name])
                # rust-cache hashes CARGO_* variables into the key.
                profile = r"CARGO_PROFILE_\w+: '\w+'"
                self.assertEqual(re.findall(profile, check), re.findall(profile, seed[name]))


if __name__ == "__main__":
    unittest.main()

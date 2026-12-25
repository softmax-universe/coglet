#!/usr/bin/env python3
"""Contract tests: every pull request and merge queue job finishes within a minute."""
import contextlib
import io
import os
from pathlib import Path
import re
import unittest
from unittest import mock

import check_ci_budget as budget

ROOT = Path(__file__).resolve().parents[2]

def triggers(workflow_name: str) -> dict[str, str]:
    text = (ROOT / ".github/workflows" / workflow_name).read_text()
    block = re.search(r"^on:\n((?:^[ #].*\n|^\n)*)", text, re.M)
    assert block is not None, f"unsupported `on:` form in {workflow_name}"
    return dict(re.findall(r"^  ([\w-]+):(.*\n(?:^ {3,}.*\n|^\n)*)", block[1], re.M))


def runs_unrequested(workflow_name: str) -> bool:
    on = triggers(workflow_name)
    if "merge_group" in on or "pull_request_target" in on:
        return True
    # A path filter does not excuse a slow job: some pull request still waits for it.
    return "pull_request" in on and "types: [labeled]" not in on["pull_request"]


def is_push_only(job: str) -> bool:
    condition = re.search(r"^    if: (.*)$", job, re.M)
    return (condition is not None and "||" not in condition[1]
            and re.match(r"github\.event_name == 'push'(?: &&|$)", condition[1]) is not None)


def workflow_names() -> list[str]:
    root = ROOT / ".github/workflows"
    return sorted(p.name for p in root.iterdir() if p.suffix in (".yml", ".yaml"))


def budgeted_jobs() -> list[tuple[str, str, str]]:
    return [
        (name, job_name, job)
        for name in workflow_names()
        if runs_unrequested(name)
        for job_name, job in parse_jobs(name).items()
        if not is_push_only(job)
    ]


def parse_job_text(text: str) -> dict[str, str]:
    body = text.split("\njobs:\n", 1)[1]
    jobs = dict(re.findall(r"^  ([\w-]+):[ ]*(?:#.*)?\n((?:^ {4}.*\n|^ *(?:#.*)?\n)*)", body, re.M))
    # Refuse a job this parser cannot read; it would otherwise escape the budget.
    headers = [line for line in body.splitlines() if re.match(r"^ {0,3}[^\s#]", line)]
    assert len(headers) == len(jobs), f"unreadable job headers: {headers}"
    return jobs


def parse_jobs(workflow_name: str) -> dict[str, str]:
    return parse_job_text((ROOT / ".github/workflows" / workflow_name).read_text())


class CiBudgetTests(unittest.TestCase):
    def test_budget_is_a_hard_limit(self):
        self.assertEqual(budget.check_budget("rust", 1000.0, 1055.0)[:2], (True, 55))
        ok, elapsed, msg = budget.check_budget("rust", 1000.0, 1056.0)
        self.assertEqual((ok, elapsed), (False, 56))
        self.assertIn("::error::", msg)

    def run_main(self, now, **env):
        out = io.StringIO()
        with mock.patch.dict(os.environ, {"CI_JOB_START_EPOCH": "1000", **env}, clear=True), \
                mock.patch.object(budget.time, "time", return_value=now), \
                contextlib.redirect_stdout(out):
            code = budget.main(["--job", "rust"])
        return code, out.getvalue().splitlines()

    def test_slow_checkout_with_quick_work_passes_with_a_warning(self):
        code, lines = self.run_main(1122.0, CI_CHECKOUT_DONE_EPOCH="1117")
        self.assertEqual(code, 0)
        self.assertRegex(lines[0], r"^::warning::Checkout for `rust` took 117s")
        self.assertEqual(lines[1], "CI budget ok for `rust`: 5s <= 55s")

    def test_quick_checkout_with_slow_work_still_fails(self):
        code, lines = self.run_main(1059.0, CI_CHECKOUT_DONE_EPOCH="1003")
        self.assertEqual(code, 1)
        self.assertEqual(lines[0], "Checkout for `rust` took 3s, not counted against the CI budget")
        self.assertIn("::error::CI budget exceeded for `rust`: 56s > 55s", lines[1])

    def test_without_a_checkout_time_the_whole_job_counts(self):
        for env in ({}, {"CI_CHECKOUT_DONE_EPOCH": ""}):
            with self.subTest(env=env):
                self.assertEqual(self.run_main(1055.0, **env),
                                 (0, ["CI budget ok for `rust`: 55s <= 55s"]))
                code, lines = self.run_main(1056.0, **env)
                self.assertEqual((code, len(lines)), (1, 1))

    def test_every_pull_request_and_queue_job_enforces_the_budget(self):
        jobs = budgeted_jobs()
        self.assertEqual({name for _, name, _ in jobs}, {
            "rust", "conformance", "swift-codegen", "python", "go", "apple-check",
            "docs", "softmax-mac-gate",
        })
        for wf_name, job_name, job in jobs:
            with self.subTest(workflow=wf_name, job=job_name):
                self.assertIn("runs-on: ubuntu-24.04", job)
                self.assertIn("CI_JOB_START_EPOCH", job)
                # Only the checkout runs between the two stamps, so nothing else is left out.
                steps = re.split(r"^      - ", job, flags=re.M)
                at = [i for i, step in enumerate(steps) if "actions/checkout@" in step]
                self.assertEqual(len(at), 1)
                self.assertTrue(steps[at[0]].startswith("uses: actions/checkout@"))
                self.assertIn('echo "CI_JOB_START_EPOCH=$(date +%s)"', steps[at[0] - 1])
                self.assertIn('echo "CI_CHECKOUT_DONE_EPOCH=$(date +%s)"', steps[at[0] + 1])
                self.assertEqual(job.count("CI_JOB_START_EPOCH="), 1)
                self.assertEqual(job.count("CI_CHECKOUT_DONE_EPOCH="), 1)
                # The check is the last step and runs whenever the job succeeds.
                last = steps[-1]
                self.assertRegex(last, rf"check_ci_budget\.py --job {job_name} --budget 55\n")
                self.assertNotRegex(last, r"(?m)^\s*if:")
                self.assertNotIn("continue-on-error", job)
                timeout = re.search(r"^    timeout-minutes:\s*(\d+)\s*$", job, re.M)
                self.assertIsNotNone(timeout, f"missing timeout-minutes in {wf_name}:{job_name}")
                self.assertLessEqual(int(timeout[1]), 3)

    def test_slow_jobs_cannot_slip_past_discovery(self):
        self.assertTrue(is_push_only("    if: github.event_name == 'push'\n"))
        self.assertTrue(is_push_only("    if: github.event_name == 'push' && needs.x.result == 'success'\n"))
        for condition in ("github.event_name == 'push' || github.event_name == 'merge_group'",
                          "github.event_name != 'push'", "always()"):
            with self.subTest(condition=condition):
                self.assertFalse(is_push_only(f"    if: {condition}\n"))
        self.assertEqual(set(parse_job_text("on:\n\njobs:\n  slow: # note\n    runs-on: x\n")), {"slow"})
        for header in ('  "slow":', "  slow: {runs-on: x}"):
            with self.subTest(header=header), self.assertRaises(AssertionError):
                parse_job_text(f"on:\n\njobs:\n{header}\n    runs-on: x\n")

    def test_release_builds_run_after_merge_instead_of_on_pull_requests(self):
        for name in ("apple-runtime-release.yml", "home-runtime.yml", "release.yml"):
            with self.subTest(workflow=name):
                on = triggers(name)
                self.assertNotIn("pull_request", on)
                self.assertIn("branches: [main]", on["push"])
                self.assertIn("paths:", on["push"])
                self.assertIn("workflow_dispatch", on)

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
                workspaces = r"workspaces: \|\n((?: {12}\S.*\n)+)"
                self.assertEqual(re.findall(workspaces, check), re.findall(workspaces, seed[name]))
                select = r"- name: Select the pinned toolchain\n(?: +if: .*\n)?( +run: \|\n(?: {10}.*\n)+)"
                self.assertEqual(re.findall(select, check), re.findall(select, seed[name]))
                # rust-cache hashes CARGO_* variables into the key.
                profile = r"CARGO_PROFILE_\w+: '\w+'"
                self.assertEqual(re.findall(profile, check), re.findall(profile, seed[name]))


if __name__ == "__main__":
    unittest.main()

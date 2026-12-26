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


def stamp_step(name: str, variable: str) -> str:
    return f'name: {name}\nrun: echo "{variable}=$(date +%s)" >> "$GITHUB_ENV"'


START_STEP = stamp_step("Record job start time for <60s CI budget", "CI_JOB_START_EPOCH")
DONE_STEP = stamp_step("Record checkout end time (left out of the CI budget)", "CI_CHECKOUT_DONE_EPOCH")
# The one step allowed ahead of the start stamp: it only launches a background process.
PRELOAD_STEPS = {"swift-codegen": r"""name: Read the Swift toolchain into memory in the background
run: |
swiftc="$(command -v swiftc)" || exit 0
usr="$(dirname "$(dirname "$(readlink -f "$swiftc")")")"
nohup bash -c "find '$usr'/bin/{swift-frontend,swift-build,swift-package,clang*} '$usr'/lib/swift/{linux,pm,host} -type f -print0 | xargs -0 -P4 -n20 cat" > /dev/null 2>&1 &"""}


def step_lines(step: str) -> str:
    """A step's lines without indentation, comments or blank lines."""
    lines = (line.strip() for line in step.splitlines())
    # go.yml runs its stamps from the root, which changes nothing they do.
    return "\n".join(line for line in lines
                     if line and not line.startswith("#") and line != "working-directory: .")


def only_checkout_is_left_out(job_name: str, job: str) -> bool:
    """Whether no work can run before the start stamp or between the two stamps but checkout."""
    steps = re.split(r"^      - ", job, flags=re.M)[1:]
    if job_name in PRELOAD_STEPS and steps and step_lines(steps[0]) == PRELOAD_STEPS[job_name]:
        steps = steps[1:]
    return (len(steps) > 2
            and step_lines(steps[0]) == START_STEP
            and steps[1].startswith("uses: actions/checkout@")
            and step_lines(steps[2]) == DONE_STEP
            and sum("actions/checkout@" in step for step in steps) == 1
            and job.count("CI_JOB_START_EPOCH=") == 1
            and job.count("CI_CHECKOUT_DONE_EPOCH=") == 1)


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
            "docs", "softmax-mac-gate", "browser-face",
        })
        for wf_name, job_name, job in jobs:
            with self.subTest(workflow=wf_name, job=job_name):
                self.assertIn("runs-on: ubuntu-24.04", job)
                self.assertIn("CI_JOB_START_EPOCH", job)
                self.assertTrue(only_checkout_is_left_out(job_name, job))
                steps = re.split(r"^      - ", job, flags=re.M)
                # The check is the last step and runs whenever the job succeeds.
                last = steps[-1]
                self.assertRegex(last, rf"check_ci_budget\.py --job {job_name} --budget 55\n")
                self.assertNotRegex(last, r"(?m)^\s*if:")
                self.assertNotIn("continue-on-error", job)
                timeout = re.search(r"^    timeout-minutes:\s*(\d+)\s*$", job, re.M)
                self.assertIsNotNone(timeout, f"missing timeout-minutes in {wf_name}:{job_name}")
                self.assertLessEqual(int(timeout[1]), 3)

    def test_no_work_can_be_left_out_of_the_budget(self):
        for wf_name, job_name, job in budgeted_jobs():
            start = re.search(r'^ +run: echo "CI_JOB_START_EPOCH=.*\n', job, re.M)[0]
            done = re.search(r'^ +run: echo "CI_CHECKOUT_DONE_EPOCH=.*\n', job, re.M)[0]
            slow = "      - run: cargo build\n"
            mutations = {
                "step before the start stamp": job.replace("    steps:\n", "    steps:\n" + slow),
                "step after checkout": job.replace(
                    "      - name: Record checkout end", slow + "      - name: Record checkout end"),
            }
            for label, run in (("start", start), ("done", done)):
                indent, command = run.rstrip("\n").split("run: ")
                for where, commands in (("before", ["cargo build", command]),
                                        ("after", [command, "cargo build"])):
                    block = "".join(f"{indent}  {line}\n" for line in commands)
                    mutations[f"work {where} the {label} echo"] = job.replace(run, f"{indent}run: |\n{block}")
                mutations[f"work chained to the {label} echo"] = job.replace(
                    run, run.rstrip("\n") + " && cargo build\n")
            if job_name in PRELOAD_STEPS:
                mutations["preload in the foreground"] = job.replace("2>&1 &\n", "2>&1\n")
            for label, mutated in mutations.items():
                with self.subTest(workflow=wf_name, job=job_name, mutation=label):
                    self.assertNotEqual(mutated, job)
                    self.assertFalse(only_checkout_is_left_out(job_name, mutated))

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

import copy
import io
import json
import subprocess
import tempfile
import unittest
import zipfile
from datetime import UTC, datetime
from pathlib import Path
from unittest.mock import patch

import softmax_mac_main as main
from ci_tree_hash import (
    ATTESTATION_STEP_NAME,
    REQUIRED_MAC_SHARDS,
    REQUIRED_MACOS_STEPS,
    REQUIRED_SNAPSHOT_STEPS,
    XCFRAMEWORK_STEP_NAME,
)


class MainSelectionTests(unittest.TestCase):
    def test_real_intervals_and_coalescing(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)

            def git(*args):
                return subprocess.check_output(
                    ["git", "-C", tmp, *args], text=True
                ).strip()

            def commit(path):
                file = repo / path
                file.parent.mkdir(parents=True, exist_ok=True)
                file.write_text("fixture")
                git("add", "-A")
                git("commit", "-qm", path)
                return git("rev-parse", "HEAD")

            def selection(base):
                return main.select_interval(repo, base, git("rev-parse", "HEAD"))

            git("init", "-q")
            git("config", "user.name", "t")
            git("config", "user.email", "t@example.invalid")
            base = commit("README.md")
            docs = commit("docs/test.md")
            self.assertEqual(selection(base), dict.fromkeys(main.FAMILIES, False))
            swift = commit("sdk/surface-swift/Sources/Wire.swift")
            self.assertEqual(
                selection(docs),
                {
                    "macos": True,
                    "ui_app": True,
                    "universal": False,
                    "xcframework": False,
                },
            )
            commit("docs/pending.md")
            self.assertEqual(
                selection(docs), selection(base)
            )  # displaced Swift push retained
            for path in (
                "apps/softmax-mac/Sources/SoftmaxApp/View.swift",
                "surfaces/face-mac/Sources/Face.swift",
            ):
                before = git("rev-parse", "HEAD")
                commit(path)
                self.assertEqual(
                    selection(before),
                    {
                        "macos": True,
                        "ui_app": True,
                        "universal": False,
                        "xcframework": False,
                    },
                )
            for path in (
                "crates/coglet-runtime/src/ffi.rs",
                "Cargo.lock",
                "apps/softmax-mac/Package.swift",
                "rust-toolchain.toml",
                ".github/workflows/softmax-mac-deep.yml",
                "unknown/input",
            ):
                before = git("rev-parse", "HEAD")
                commit(path)
                self.assertTrue(all(selection(before).values()), path)
            self.assertFalse(any(selection(git("rev-parse", "HEAD")).values()))
            before = git("rev-parse", "HEAD")
            (repo / "docs/test.md").unlink()
            git("add", "-A")
            git("commit", "-qm", "delete")
            self.assertTrue(all(selection(before).values()))
            self.assertTrue(all(selection("").values()))
            self.assertTrue(all(selection("f" * 40).values()))
            self.assertTrue(
                all(selection(swift).values())
            )  # whole interval, not parent

    def test_non_ffi_runtime_keeps_native_packaging_without_ui(self):
        with (
            patch.object(
                main,
                "changed_paths_from_git",
                return_value=["crates/coglet-runtime/src/surface.rs"],
            ),
            patch.object(main.subprocess, "run") as run,
        ):
            run.return_value.returncode = 0
            run.return_value.stdout = b""
            result = main.select_interval(Path("."), "a" * 40, "b" * 40)
            self.assertEqual(
                result,
                {
                    "macos": True,
                    "ui_app": False,
                    "universal": False,
                    "xcframework": True,
                },
            )

    def test_transport_errors_fall_back_to_everything(self):
        for error in (OSError("offline"), ValueError("bad payload"), KeyError("jobs")):
            with patch.object(main, "verified_baseline", side_effect=error):
                self.assertTrue(
                    all(
                        main.main_selection(
                            Path("."),
                            {
                                "GITHUB_TOKEN": "fixture",
                                "REPO_SLUG": "owner/repo",
                                "GITHUB_SHA": "a" * 40,
                                "CURRENT_RUN_ID": "4",
                            },
                        ).values()
                    )
                )


class BaselineTests(unittest.TestCase):
    def setUp(self):
        self.now = datetime(2026, 12, 30, tzinfo=UTC)
        self.run = {
            "id": 1,
            "status": "completed",
            "conclusion": "success",
            "path": main.WORKFLOW,
            "event": "schedule",
            "head_branch": "main",
            "repository": {"full_name": "owner/repo"},
            "head_repository": {"full_name": "owner/repo"},
            "head_sha": "a" * 40,
            "created_at": "2026-12-29T00:00:00Z",
            "run_attempt": 1,
        }
        required = {k: list(v) for k, v in REQUIRED_MAC_SHARDS.items()}
        required["macos-app-release"] += list(REQUIRED_MACOS_STEPS)
        required["macos-runtime-conformance"].append(XCFRAMEWORK_STEP_NAME)
        required["macos-snapshots"] = list(REQUIRED_SNAPSHOT_STEPS)
        required["macos-ui-tests-2"] = ["Build and test app (UI shard 2)"]
        required["softmax-mac-deep-gate"] = [
            "Require path selection and selected native build",
            ATTESTATION_STEP_NAME,
        ]
        self.jobs = {
            "total_count": len(required),
            "jobs": [
                {
                    "name": name,
                    "status": "completed",
                    "conclusion": "success",
                    "run_attempt": 1,
                    "steps": [
                        {"name": step, "conclusion": "success"} for step in steps
                    ],
                }
                for name, steps in required.items()
            ],
        }
        self.payload = {
            "schema": 1,
            "suite": "softmax-mac",
            "tree_hash": "b" * 64,
            "checked_out_sha": "a" * 40,
            "run_id": "1",
            "run_attempt": "1",
            "event_name": "schedule",
            "ui_app": True,
            "xcframework": True,
            "universal": True,
        }
        self.runs = [self.run]
        self.partial_jobs = False
        self.cancelled_jobs = {"total_count": 0, "jobs": []}
        self.requests = []

    def baseline(self, head="c" * 40):
        outer = self

        class Client:
            def get_json(self, path):
                outer.requests.append(path)
                if "/jobs?filter=all&" in path:
                    return outer.cancelled_jobs
                if "/workflows/" in path:
                    return {"workflow_runs": outer.runs}
                if "/jobs?" in path:
                    if "/runs/2/" in path and outer.partial_jobs:
                        partial = copy.deepcopy(outer.jobs)
                        partial["jobs"][0]["conclusion"] = "skipped"
                        return partial
                    return outer.jobs
                return {
                    "total_count": 1,
                    "artifacts": [
                        {
                            "name": "Verified-ci-softmax-mac-" + "b" * 64,
                            "expired": False,
                            "archive_download_url": "fixture",
                        }
                    ],
                }

            def get_zip_bytes(self, url):
                stream = io.BytesIO()
                with zipfile.ZipFile(stream, "w") as z:
                    z.writestr("attestation.json", json.dumps(outer.payload))
                return stream.getvalue()

        with (
            patch.object(main.subprocess, "run") as git,
            patch.object(main, "compute_suite_tree_hash", return_value="b" * 64),
        ):
            git.return_value.returncode = 0
            return main.verified_baseline(
                Client(), Path("."), "owner/repo", head, "99", self.now
            )

    def test_full_success_is_baseline(self):
        self.assertEqual(self.baseline(), "a" * 40)

    def test_failed_cancelled_stale_or_wrong_run_is_not_baseline(self):
        for key, value in [
            ("conclusion", "failure"),
            ("conclusion", "cancelled"),
            ("created_at", "2026-01-01T00:00:00Z"),
            ("event", "workflow_dispatch"),
            ("event", "push"),
            ("head_branch", "feature"),
            ("path", "other.yml"),
        ]:
            with self.subTest(key=key, value=value):
                self.run[key] = value
                self.assertEqual(self.baseline(), "")
                self.setUp()

    def test_partial_success_never_advances_baseline(self):
        self.jobs["jobs"][0]["conclusion"] = "skipped"
        self.assertEqual(self.baseline(), "")
        for key in ("ui_app", "xcframework", "universal"):
            self.setUp()
            self.payload[key] = False
            self.assertEqual(self.baseline(), "")
        for key, value in [
            ("checked_out_sha", "d" * 40),
            ("run_attempt", "2"),
            ("event_name", "workflow_dispatch"),
        ]:
            self.setUp()
            self.payload[key] = value
            self.assertEqual(self.baseline(), "")

    def test_successful_run_of_head_means_main_is_unchanged(self):
        # Even a partial one: it ran all that was selected for this commit.
        self.jobs["jobs"][0]["conclusion"] = "skipped"
        self.assertEqual(self.baseline(head="a" * 40), "a" * 40)
        self.run["conclusion"] = "failure"
        self.assertEqual(self.baseline(head="a" * 40), "")

    def test_newer_failed_run_does_not_fall_back_to_old_success(self):
        failed = copy.deepcopy(self.run)
        failed.update(id=2, conclusion="failure")
        self.runs.insert(0, failed)
        self.assertEqual(self.baseline(), "")

    def test_jobless_cancellations_walk_to_verified_ancestor(self):
        for run_id in (2, 3, 4):
            cancelled = copy.deepcopy(self.run)
            cancelled.update(id=run_id, conclusion="cancelled", head_sha="d" * 40)
            self.runs.insert(0, cancelled)
        self.assertEqual(self.baseline(), "a" * 40)
        for run_id in (2, 3, 4):
            self.assertIn(
                f"/repos/owner/repo/actions/runs/{run_id}/jobs?filter=all&per_page=100",
                self.requests,
            )
        self.assertFalse(any("/runs/2/artifacts" in p for p in self.requests))

    def test_cancelled_run_with_any_job_blocks_older_success(self):
        cancelled = copy.deepcopy(self.run)
        cancelled.update(id=2, conclusion="cancelled", run_attempt=2)
        self.runs.insert(0, cancelled)
        for status in ("success", "failure", "cancelled", "skipped"):
            with self.subTest(status=status):
                # Even a skipped job, or work from a previous attempt, is not
                # the no-jobs pending cancellation that we may traverse.
                self.cancelled_jobs = {
                    "total_count": 1,
                    "jobs": [{"run_attempt": 1, "conclusion": status}],
                }
                self.assertEqual(self.baseline(), "")

    def test_inconsistent_or_paginated_cancelled_jobs_block_baseline(self):
        cancelled = copy.deepcopy(self.run)
        cancelled.update(id=2, conclusion="cancelled")
        self.runs.insert(0, cancelled)
        for jobs in (
            {"total_count": 1, "jobs": []},
            {"total_count": 101, "jobs": []},
            {"total_count": 0, "jobs": [{}]},
        ):
            with self.subTest(jobs=jobs):
                self.cancelled_jobs = jobs
                self.assertEqual(self.baseline(), "")

    def test_jobless_cancel_does_not_hide_a_failure_or_seed_baseline(self):
        cancelled = copy.deepcopy(self.run)
        cancelled.update(id=2, conclusion="cancelled")
        self.runs.insert(0, cancelled)
        self.run["conclusion"] = "failure"
        self.assertEqual(self.baseline(), "")
        self.runs = [cancelled]
        self.assertEqual(self.baseline(), "")

    def test_jobless_cancel_still_requires_valid_run_metadata(self):
        cancelled = copy.deepcopy(self.run)
        cancelled.update(id=2, conclusion="cancelled", head_branch="feature")
        self.runs.insert(0, cancelled)
        self.assertEqual(self.baseline(), "")
        self.assertFalse(any("/runs/2/jobs?" in p for p in self.requests))

    def test_wrong_attempt_or_missing_steps_is_not_evidence(self):
        self.jobs["jobs"][0]["run_attempt"] = 2
        self.assertEqual(self.baseline(), "")
        self.setUp()
        self.jobs["jobs"][0]["steps"][0]["conclusion"] = "skipped"
        self.assertEqual(self.baseline(), "")

    def test_partial_run_walks_to_full_ancestor(self):
        partial = copy.deepcopy(self.run)
        partial["id"] = 2
        self.runs.insert(0, partial)
        self.partial_jobs = True
        self.assertEqual(self.baseline(), "a" * 40)


class DeepSignalTests(unittest.TestCase):
    def signal(self, *runs, jobs=0):
        class Client:
            def get_json(self, path):
                if "/jobs?" in path:
                    return {"total_count": jobs}
                assert "event=schedule" in path and "branch=main" in path
                return {
                    "workflow_runs": [
                        {
                            "id": i,
                            "status": status,
                            "conclusion": conclusion,
                            "run_attempt": attempt,
                            "head_sha": f"sha{i}",
                            "html_url": f"url{i}",
                        }
                        for i, (status, conclusion, attempt) in enumerate(runs)
                    ]
                }

        return main.deep_signal(Client(), "owner/repo")

    def test_red_until_a_later_success(self):
        passed = ("completed", "success", 1)
        failed = ("completed", "failure", 1)
        running = ("in_progress", None, 1)
        self.assertTrue(self.signal()[0])
        self.assertTrue(self.signal(passed, failed)[0])
        self.assertEqual(
            self.signal(running, failed, passed),
            (False, "Softmax Mac deep failure on sha1: url1"),
        )
        self.assertFalse(self.signal(("queued", None, 2), passed)[0])
        self.assertTrue(self.signal(running)[0])  # nothing has failed yet

    def test_only_a_jobless_cancellation_is_passed_over(self):
        cancelled = ("completed", "cancelled", 1)
        passed = ("completed", "success", 1)
        self.assertTrue(self.signal(cancelled, passed)[0])
        self.assertFalse(self.signal(cancelled, passed, jobs=1)[0])


if __name__ == "__main__":
    unittest.main()

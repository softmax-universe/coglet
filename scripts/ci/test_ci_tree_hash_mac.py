#!/usr/bin/env python3
"""Softmax Mac suite coverage for the shared ci_tree_hash engine."""
from __future__ import annotations

from http.server import BaseHTTPRequestHandler, HTTPServer
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import unittest
import urllib.request
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import softmax_mac_paths  # noqa: E402
import ci_tree_hash as th  # noqa: E402
from ci_inputs import StripCrossOriginAuthRedirectHandler  # noqa: E402
from test_ci_tree_hash import _MockGitHubServer  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
MAC = "softmax-mac"


def _is_input(path: str) -> bool:
    return th.is_suite_tree_input(MAC, path)


def _make_attestation_zip(payload: dict) -> bytes:
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        zf.writestr(th.ATTESTATION_FILENAME, json.dumps(payload))
    return buf.getvalue()


def _shard_jobs(*, xcframework=False, ui_app=True, runtime_host=True, conclusion="success"):
    jobs = []
    for name, required in th.REQUIRED_MAC_SHARDS.items():
        steps = [{"name": step, "conclusion": "success"} for step in required
                 if runtime_host or step != th.RUNTIME_HOST_STEP_NAME]
        if name == "macos-runtime-conformance" and xcframework:
            steps.append({"name": th.XCFRAMEWORK_STEP_NAME, "conclusion": "success"})
        if name == "macos-app-release" and ui_app:
            steps += [{"name": step, "conclusion": "success"} for step in th.REQUIRED_MACOS_STEPS]
        jobs.append({"name": name, "status": "completed", "conclusion": conclusion, "steps": steps})
    if ui_app:
        jobs.append({"name": "macos-ui-tests-2", "status": "completed", "conclusion": conclusion,
                     "steps": [{"name": "Build and test app (UI shard 2)", "conclusion": "success"}]})
    jobs.append({"name": "softmax-mac-gate", "status": "completed", "conclusion": "success",
                 "steps": [{"name": step, "conclusion": "success"} for step in
                           ["Require path selection and selected native build", th.ATTESTATION_STEP_NAME]]})
    return jobs


class MacShardValidationTests(unittest.TestCase):
    def verify(self, jobs, **kwargs):
        by_name = {}
        for job in jobs:
            by_name.setdefault(job["name"], []).append(job)
        return th._verify_mac_jobs(by_name, run_id=1, require_xcframework=False,
                                   require_attestation_step=True, require_ui_app=False, **kwargs)[0]

    def test_every_shard_and_aggregate_must_be_unique_and_successful(self):
        import copy
        good = _shard_jobs(ui_app=False)
        self.assertTrue(self.verify(good))
        for index, job in enumerate(good):
            with self.subTest(job=job["name"]):
                self.assertFalse(self.verify(good[:index] + good[index + 1:]))
                self.assertFalse(self.verify(good + [job]))
                for conclusion in ("failure", "skipped", "cancelled", ""):
                    bad = copy.deepcopy(good)
                    bad[index]["conclusion"] = conclusion
                    self.assertFalse(self.verify(bad))
                for step_index in range(len(job["steps"])):
                    bad = copy.deepcopy(good)
                    bad[index]["steps"][step_index]["conclusion"] = "skipped"
                    self.assertFalse(self.verify(bad))
                    del bad[index]["steps"][step_index]
                    self.assertFalse(self.verify(bad))

    def test_workflow_attests_only_after_all_shards_and_snapshot_success(self):
        workflow = (ROOT / ".github/workflows/softmax-mac-deep.yml").read_text()
        import re
        jobs = dict(re.findall(r"^  ([\w-]+):\n(.*?)(?=^  [\w-]+:\n|\Z)", workflow, re.M | re.S))
        gate = jobs["softmax-mac-deep-gate"]
        for name in ("changes", "macos-snapshots", "macos-ui-tests-2", *th.REQUIRED_MAC_SHARDS):
            self.assertIn(name, gate.split("    steps:")[0])
        self.assertLess(gate.index("Require path selection and selected native build"),
                        gate.index(th.ATTESTATION_STEP_NAME))
        for name, required in th.REQUIRED_MAC_SHARDS.items():
            job = jobs[name]
            self.assertIn("needs: changes", job)
            self.assertIn("runs-on: macos-latest", job)
            for step in required:
                self.assertIn("name: " + step, job)
            self.assertNotIn(th.ATTESTATION_STEP_NAME, job)
        for step in th.REQUIRED_MACOS_STEPS:
            self.assertIn("name: " + step, jobs["macos-app-release"])


class TreeHashDeterminismTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.repo = Path(self.tmp.name)
        self.git("init", "-b", "main")
        self.git("config", "user.email", "ci@example.invalid")
        self.git("config", "user.name", "CI Fixture")
        self._write("apps/softmax-mac/Sources/App.swift", "struct App {}\n")
        self._write("Cargo.lock", "# lock v1\n")
        self._write(".github/workflows/softmax-mac.yml", "name: Softmax Mac\n")
        self._write("docs/plan.md", "# plan v1\n")
        self.git("add", ".")
        self.git("commit", "-m", "initial")
        self.base_sha = self.git("rev-parse", "HEAD")

    def git(self, *args: str) -> str:
        return subprocess.check_output(
            ["git", "-C", str(self.repo), *args], text=True
        ).strip()

    def _write(self, rel: str, content: str, executable: bool = False) -> Path:
        p = self.repo / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(content, encoding="utf-8")
        if executable:
            p.chmod(0o755)
        return p

    def test_every_softmax_mac_path_is_a_tree_input(self):
        for f in softmax_mac_paths.FILES:
            self.assertTrue(_is_input(f), f)
        for prefix in softmax_mac_paths.PREFIXES:
            self.assertTrue(_is_input(prefix + "example.txt"), prefix)
        self.assertTrue(_is_input("apps/softmax-mac/Package.resolved"))
        self.assertTrue(_is_input("Package.resolved"))
        self.assertTrue(_is_input("spec/tests/Gemfile.lock"))
        self.assertTrue(_is_input("spec/tests/reference_cddl.py"))
        self.assertTrue(_is_input("spec/tests/reference_cddl.rb"))
        self.assertTrue(_is_input("docs/adr/0003-determinism-rules.md"))
        self.assertTrue(_is_input("crates/coglet-engine/src/nancanon.rs"))
        self.assertTrue(_is_input("crates/coglet-runtime/examples/qualify_apple_guest.rs"))
        self.assertTrue(_is_input("codegen/swift.py"))
        self.assertFalse(_is_input("docs/adr/0031.md"))
        self.assertTrue(_is_input("crates/coglet-hub/src/lib.rs"))
        self.assertFalse(_is_input(".github/workflows/wamr-platforms.yml"))

    def test_unrelated_commits_preserve_hash_while_mac_edits_and_modes_change_it(self):
        h0 = th.compute_suite_tree_hash(self.repo, MAC, "HEAD")
        self.assertRegex(h0, r"^[0-9a-f]{64}$")

        # Unrelated docs and other workflow commits must NOT alter the hash.
        self._write("docs/plan.md", "# plan v2\n")
        self._write("crates/coglet-cli/src/lib.rs", "pub fn cli() {}\n")
        self._write(".github/workflows/swift.yml", "name: swift\n")
        self.git("add", ".")
        self.git("commit", "-m", "unrelated")
        h_unrelated = th.compute_suite_tree_hash(self.repo, MAC, "HEAD")
        self.assertEqual(h0, h_unrelated)

        # Changing file content in apps/softmax-mac MUST alter the hash.
        self._write("apps/softmax-mac/Sources/App.swift", "struct App { let x = 1 }\n")
        self.git("add", ".")
        self.git("commit", "-m", "mac edit")
        h_edited = th.compute_suite_tree_hash(self.repo, MAC, "HEAD")
        self.assertNotEqual(h0, h_edited)

        # Changing executable mode bit (100644 -> 100755) without changing blob content MUST alter hash.
        script = self._write("apps/softmax-mac/scripts/run.sh", "#!/bin/sh\necho hi\n", executable=False)
        self.git("add", ".")
        self.git("commit", "-m", "add script non-exec")
        h_non_exec = th.compute_suite_tree_hash(self.repo, MAC, "HEAD")
        script.chmod(0o755)
        self.git("add", ".")
        self.git("commit", "-m", "chmod +x")
        h_exec = th.compute_suite_tree_hash(self.repo, MAC, "HEAD")
        self.assertNotEqual(h_non_exec, h_exec)

        # Unusual filenames (spaces & newlines) are hashed losslessly.
        self._write("apps/softmax-mac/Sources/with space\nand newline.swift", "let y = 2\n")
        self.git("add", ".")
        self.git("commit", "-m", "unusual filename")
        h_unusual = th.compute_suite_tree_hash(self.repo, MAC, "HEAD")
        self.assertNotEqual(h_exec, h_unusual)

    def test_hub_non_build_edits_preserve_hash_but_helper_edits_invalidate(self):
        excluded = [
            "crates/coglet-hub/tests/promotion/build_compiled.rs",
            "crates/coglet-hub/tests/build/compiled_qualification.rs",
            "crates/coglet-hub/README.md",
            "crates/coglet-hub/docs/nested/notes.md",
            "crates/coglet-hub/check_r3.py",
            "crates/coglet-hub/pre_check_r3_extra.py",
        ]
        included = [
            "crates/coglet-hub/src/lib.rs",
            "crates/coglet-hub/src/work_service.rs",
            "crates/coglet-hub/src/browser_process.rs",
            "crates/coglet-hub/src/bin/browser_installed_host.rs",
            "crates/coglet-hub/Cargo.toml",
            "crates/coglet-hub/build.rs",
        ]
        for path in excluded + included:
            self._write(path, "initial\n")
        self.git("add", ".")
        self.git("commit", "-m", "hub inputs")
        previous = th.compute_suite_tree_hash(self.repo, MAC, "HEAD")
        for path in excluded + included:
            with self.subTest(path=path):
                selected = path in included
                self.assertEqual(_is_input(path), selected)
                self._write(path, "changed\n")
                self.git("add", ".")
                self.git("commit", "-m", "edit " + path)
                current = th.compute_suite_tree_hash(self.repo, MAC, "HEAD")
                self.assertEqual(previous == current, not selected)
                previous = current

    def test_real_checkout_computes_nonempty_hash(self):
        real_hash = th.compute_suite_tree_hash(ROOT, MAC, "HEAD")
        self.assertRegex(real_hash, r"^[0-9a-f]{64}$")

    def test_empty_mac_tree_fails_closed(self):
        with tempfile.TemporaryDirectory() as empty_tmp:
            repo = Path(empty_tmp)
            subprocess.run(["git", "-C", str(repo), "init", "-q"], check=True)
            subprocess.run(["git", "-C", str(repo), "config", "user.email", "a@b.c"], check=True)
            subprocess.run(["git", "-C", str(repo), "config", "user.name", "A"], check=True)
            (repo / "README.md").write_text("docs only\n")
            subprocess.run(["git", "-C", str(repo), "add", "."], check=True)
            subprocess.run(["git", "-C", str(repo), "commit", "-qm", "docs"], check=True)
            with self.assertRaises(ValueError):
                th.compute_suite_tree_hash(repo, MAC, "HEAD")


class ReuseVerificationTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.repo = Path(self.tmp.name)
        subprocess.run(["git", "-C", str(self.repo), "init", "-qb", "main"], check=True)
        subprocess.run(["git", "-C", str(self.repo), "config", "user.email", "ci@example.invalid"], check=True)
        subprocess.run(["git", "-C", str(self.repo), "config", "user.name", "CI"], check=True)
        (self.repo / "apps/softmax-mac").mkdir(parents=True)
        (self.repo / "apps/softmax-mac/App.swift").write_text("struct App {}\n")
        subprocess.run(["git", "-C", str(self.repo), "add", "."], check=True)
        subprocess.run(["git", "-C", str(self.repo), "commit", "-qm", "c1"], check=True)
        self.c1 = subprocess.check_output(["git", "-C", str(self.repo), "rev-parse", "HEAD"], text=True).strip()
        self.tree_hash = th.compute_suite_tree_hash(self.repo, MAC, self.c1)
        self.repo_slug = "softmax-universe/coglet"

    def _register_valid_artifact_run(
        self,
        srv: _MockGitHubServer,
        *,
        run_id: int = 1001,
        repo_id: int = 42,
        head_repo_id: int = 42,
        head_repo_full_name: str = "softmax-universe/coglet",
        run_conclusion: str = "success",
        macos_conclusion: str = "success",
        workflow_path: str = th.WORKFLOW_PATHS[MAC],
        xcframework: bool = False,
        universal: bool = False,
        ui_app: bool = True,
        runtime_host: bool = True,
        attestation_tree_hash: str | None = None,
        attestation_run_id: int | None = None,
    ):
        art_name = th.artifact_name_for_suite_hash(MAC, self.tree_hash)
        srv.routes[f"/repos/{self.repo_slug}/actions/artifacts?name={art_name}&per_page=20"] = (
            200,
            {
                "total_count": 1,
                "artifacts": [
                    {
                        "id": 9001,
                        "name": art_name,
                        "size_in_bytes": 256,
                        "expired": False,
                        "archive_download_url": f"{srv.api_base}/repos/{self.repo_slug}/actions/artifacts/9001/zip",
                        "workflow_run": {
                            "id": run_id,
                            "repository_id": repo_id,
                            "head_repository_id": head_repo_id,
                            "head_sha": self.c1,
                        },
                    }
                ],
            },
            {},
        )
        # Redirect from API host to separate blob host (verifies Authorization stripping!).
        srv.routes[f"/repos/{self.repo_slug}/actions/artifacts/9001/zip"] = (
            302,
            b"",
            {"Location": f"{srv.blob_base}/sas/artifact-9001.zip"},
        )
        zip_bytes = _make_attestation_zip(
            {
                "schema": 1,
                "suite": MAC,
                "tree_hash": attestation_tree_hash or self.tree_hash,
                "checked_out_sha": self.c1,
                "event_name": "pull_request",
                "ui_app": ui_app,
                "xcframework": xcframework,
                "universal": universal,
                "run_id": str(attestation_run_id if attestation_run_id is not None else run_id),
                "run_attempt": "1",
            }
        )
        srv.routes["blob:/sas/artifact-9001.zip"] = (200, zip_bytes, {})
        srv.routes[f"/repos/{self.repo_slug}/actions/runs/{run_id}"] = (
            200,
            {
                "id": run_id,
                "status": "completed",
                "conclusion": run_conclusion,
                "path": workflow_path,
                "event": "pull_request",
                "repository": {"full_name": self.repo_slug},
                "head_repository": {"full_name": head_repo_full_name},
            },
            {},
        )
        srv.routes[f"/repos/{self.repo_slug}/actions/runs/{run_id}/jobs?per_page=100"] = (
            200,
            {
                "jobs": [
                    *_shard_jobs(xcframework=xcframework, ui_app=ui_app,
                                 runtime_host=runtime_host, conclusion=macos_conclusion),
                    {
                        "name": "macos-snapshots",
                        "status": "completed",
                        "conclusion": "success" if ui_app else "skipped",
                        "steps": [
                            {
                                "name": step_name,
                                "conclusion": "success" if ui_app else "skipped",
                            }
                            for step_name in th.REQUIRED_SNAPSHOT_STEPS
                        ],
                    },
                ]
            },
            {},
        )
        srv.routes[f"/repos/{self.repo_slug}/actions/workflows/softmax-mac.yml/runs?status=success&per_page=20"] = (
            200,
            {"workflow_runs": []},
            {},
        )

    def test_valid_pr_attestation_reuses_and_strips_auth_on_blob_redirect(self):
        with _MockGitHubServer() as srv:
            self._register_valid_artifact_run(srv, xcframework=False)
            ok, msg = th.check_reuse(
                suite=MAC,
                repo_slug=self.repo_slug,
                tree_hash=self.tree_hash,
                token="ghs_secret_token",
                repo_dir=self.repo,
                current_run_id="2002",
                require_xcframework=False,
                api_base=srv.api_base,
            )
            self.assertTrue(ok, msg)
            self.assertEqual(len(srv.blob_requests), 1)
            self.assertEqual(srv.blob_requests[0]["auth"], "")
            self.assertTrue(all(r["auth"] == "Bearer ghs_secret_token" for r in srv.api_requests))

    def test_deep_artifact_uses_deep_gate_and_retains_all_proofs(self):
        for bad in (None, "wrong_sha", "missing_gate", "failed_shard", "missing_snapshot"):
            with self.subTest(bad=bad), _MockGitHubServer() as srv:
                self._register_valid_artifact_run(
                    srv, workflow_path=".github/workflows/softmax-mac-deep.yml")
                route = f"/repos/{self.repo_slug}/actions/runs/1001/jobs?per_page=100"
                jobs = srv.routes[route][1]["jobs"]
                for job in jobs:
                    if job["name"] == "softmax-mac-gate":
                        job["name"] = "softmax-mac-deep-gate"
                        if bad == "missing_gate":
                            job["steps"] = []
                    if job["name"] == "macos-runtime-conformance" and bad == "failed_shard":
                        job["conclusion"] = "failure"
                    if job["name"] == "macos-snapshots" and bad == "missing_snapshot":
                        job["steps"] = []
                ok, msg = th.check_reuse(
                    suite=MAC, repo_slug=self.repo_slug, tree_hash=self.tree_hash,
                    token="fixture", repo_dir=self.repo, current_run_id="2002",
                    expected_sha="a" * 40 if bad == "wrong_sha" else self.c1,
                    api_base=srv.api_base)
                self.assertEqual(ok, bad is None, msg)

    def test_full_dispatch_reuse_requires_universal_exact_commit_and_all_shards(self):
        for bad in (None, "universal", "xcframework", "ui_app", "sha", "gate", "shard"):
            with self.subTest(bad=bad), _MockGitHubServer() as srv:
                self._register_valid_artifact_run(
                    srv, workflow_path=".github/workflows/softmax-mac-deep.yml",
                    universal=bad != "universal", xcframework=bad != "xcframework",
                    ui_app=bad != "ui_app")
                jobs = srv.routes[f"/repos/{self.repo_slug}/actions/runs/1001/jobs?per_page=100"][1]["jobs"]
                for job in jobs:
                    if job["name"] == "softmax-mac-gate":
                        job["name"] = "softmax-mac-deep-gate"
                        if bad == "gate":
                            job["steps"] = []
                    if job["name"] == "macos-ui-tests-2" and bad == "shard":
                        job["conclusion"] = "skipped"
                ok, msg = th.check_reuse(
                    suite=MAC, repo_slug=self.repo_slug, tree_hash=self.tree_hash,
                    token="fixture", repo_dir=self.repo, current_run_id="2002",
                    expected_sha="a" * 40 if bad == "sha" else self.c1,
                    require_universal=True, require_xcframework=True,
                    require_ui_app=True, api_base=srv.api_base)
                self.assertEqual(ok, bad is None, msg)

    def test_rejects_fork_pr_skipped_macos_cancelled_run_and_forged_payload(self):
        cases = [
            {"name": "fork_repo_id", "head_repo_id": 999},
            {"name": "fork_repo_name", "head_repo_full_name": "attacker/coglet"},
            {"name": "cancelled_run", "run_conclusion": "cancelled"},
            {"name": "skipped_macos_job", "macos_conclusion": "skipped"},
            {"name": "wrong_workflow", "workflow_path": ".github/workflows/other.yml"},
            {"name": "mismatched_payload_hash", "attestation_tree_hash": "0" * 64},
            {"name": "mismatched_payload_run_id", "attestation_run_id": 7777},
        ]
        for kwargs in cases:
            label = kwargs.pop("name")
            with self.subTest(case=label), _MockGitHubServer() as srv:
                self._register_valid_artifact_run(srv, **kwargs)
                ok, _ = th.check_reuse(
                suite=MAC,
                    repo_slug=self.repo_slug,
                    tree_hash=self.tree_hash,
                    token="ghs_secret",
                    repo_dir=self.repo,
                    current_run_id="2002",
                    api_base=srv.api_base,
                )
                self.assertFalse(ok, label)

    def test_rejects_expired_self_run_missing_steps_oversized_and_scheme_downgrade(self):
        # 1. Self-match on current_run_id is rejected.
        with _MockGitHubServer() as srv:
            self._register_valid_artifact_run(srv, run_id=1001)
            ok, _ = th.check_reuse(
                suite=MAC,
                repo_slug=self.repo_slug,
                tree_hash=self.tree_hash,
                token="ghs_secret",
                repo_dir=self.repo,
                current_run_id="1001",
                api_base=srv.api_base,
            )
            self.assertFalse(ok)

        # 2. Expired artifact is rejected.
        art_name = th.artifact_name_for_suite_hash(MAC, self.tree_hash)
        with _MockGitHubServer() as srv:
            self._register_valid_artifact_run(srv, run_id=1001)
            srv.routes[f"/repos/{self.repo_slug}/actions/artifacts?name={art_name}&per_page=20"][1][
                "artifacts"
            ][0]["expired"] = True
            ok, _ = th.check_reuse(
                suite=MAC,
                repo_slug=self.repo_slug,
                tree_hash=self.tree_hash,
                token="ghs_secret",
                repo_dir=self.repo,
                api_base=srv.api_base,
            )
            self.assertFalse(ok)

        # 3. Missing REQUIRED_MACOS_STEPS or ATTESTATION_STEP_NAME is rejected.
        for job_index, missing_step in [(2, th.REQUIRED_MACOS_STEPS[0]), (4, th.ATTESTATION_STEP_NAME)]:
            with self.subTest(missing_step=missing_step), _MockGitHubServer() as srv:
                self._register_valid_artifact_run(srv, run_id=1001)
                jobs_route = f"/repos/{self.repo_slug}/actions/runs/1001/jobs?per_page=100"
                steps = srv.routes[jobs_route][1]["jobs"][job_index]["steps"]
                srv.routes[jobs_route][1]["jobs"][job_index]["steps"] = [
                    s for s in steps if s["name"] != missing_step
                ]
                ok, _ = th.check_reuse(
                suite=MAC,
                    repo_slug=self.repo_slug,
                    tree_hash=self.tree_hash,
                    token="ghs_secret",
                    repo_dir=self.repo,
                    api_base=srv.api_base,
                )
                self.assertFalse(ok)

        # 4. Decompressed zip bomb (> MAX_ATTESTATION_BYTES despite tiny compressed size) is rejected.
        huge_buf = io.BytesIO()
        with zipfile.ZipFile(huge_buf, "w", compression=zipfile.ZIP_DEFLATED) as zf:
            zf.writestr(th.ATTESTATION_FILENAME, "A" * (th.MAX_ATTESTATION_BYTES + 1024))
        ok_bomb, reason = th._verify_attestation_zip(
            huge_buf.getvalue(),
            expected_suite=MAC,
            expected_tree_hash=self.tree_hash,
            expected_run_id=1001,
            require_xcframework=False,
        )
        self.assertFalse(ok_bomb)
        self.assertIn("size cap", reason)

        # 5. Same-host https -> http scheme downgrade strips Authorization header.
        handler = StripCrossOriginAuthRedirectHandler()
        orig_req = urllib.request.Request(
            "https://api.example.test/download",
            headers={"Authorization": "Bearer secret"},
        )
        redirected = handler.redirect_request(
            orig_req, None, 302, "Found", {}, "http://api.example.test/download"
        )
        self.assertNotIn("Authorization", redirected.headers)
        self.assertNotIn("Authorization", redirected.unredirected_hdrs)

    def test_xcframework_requirement_enforced(self):
        with _MockGitHubServer() as srv:
            self._register_valid_artifact_run(srv, xcframework=False)
            ok, _ = th.check_reuse(
                suite=MAC,
                repo_slug=self.repo_slug,
                tree_hash=self.tree_hash,
                token="ghs_secret",
                repo_dir=self.repo,
                require_xcframework=True,
                api_base=srv.api_base,
            )
            self.assertFalse(ok)

        with _MockGitHubServer() as srv:
            self._register_valid_artifact_run(srv, xcframework=True)
            ok, msg = th.check_reuse(
                suite=MAC,
                repo_slug=self.repo_slug,
                tree_hash=self.tree_hash,
                token="ghs_secret",
                repo_dir=self.repo,
                require_xcframework=True,
                api_base=srv.api_base,
            )
            self.assertTrue(ok, msg)

    def test_ui_app_requirement_prevents_runtime_only_bypass_while_allowing_runtime_only_reuse(self):
        # A runtime-only (ui_app=False) attestation MUST NEVER satisfy require_ui_app=True.
        with _MockGitHubServer() as srv:
            self._register_valid_artifact_run(srv, ui_app=False, runtime_host=True)
            ok_ui_required, _ = th.check_reuse(
                suite=MAC,
                repo_slug=self.repo_slug,
                tree_hash=self.tree_hash,
                token="ghs_secret",
                repo_dir=self.repo,
                require_ui_app=True,
                api_base=srv.api_base,
            )
            self.assertFalse(ok_ui_required)

            # Successful UI steps cannot override a runtime-only attestation payload.
            jobs_route = f"/repos/{self.repo_slug}/actions/runs/1001/jobs?per_page=100"
            srv.routes[jobs_route][1]["jobs"] = _shard_jobs(ui_app=True) + [{
                "name": "macos-snapshots", "status": "completed", "conclusion": "success",
                "steps": [{"name": step, "conclusion": "success"} for step in th.REQUIRED_SNAPSHOT_STEPS],
            }]
            ok_forged_steps, _ = th.check_reuse(
                suite=MAC,
                repo_slug=self.repo_slug,
                tree_hash=self.tree_hash,
                token="ghs_secret",
                repo_dir=self.repo,
                require_ui_app=True,
                api_base=srv.api_base,
            )
            self.assertFalse(ok_forged_steps)

        # Conversely, a runtime-only merge_group (require_ui_app=False) CAN reuse a
        # verified runtime-only PR run iff RuntimeHostTests + HelperCrashRecoveryTests succeeded.
        with _MockGitHubServer() as srv:
            self._register_valid_artifact_run(srv, ui_app=False, runtime_host=True)
            ok_runtime_reuse, msg = th.check_reuse(
                suite=MAC,
                repo_slug=self.repo_slug,
                tree_hash=self.tree_hash,
                token="ghs_secret",
                repo_dir=self.repo,
                require_ui_app=False,
                api_base=srv.api_base,
            )
            self.assertTrue(ok_runtime_reuse, msg)

        # If RuntimeHostTests was missing/skipped, require_ui_app=False rejects it too.
        with _MockGitHubServer() as srv:
            self._register_valid_artifact_run(srv, ui_app=False, runtime_host=False)
            ok_missing_runtime, _ = th.check_reuse(
                suite=MAC,
                repo_slug=self.repo_slug,
                tree_hash=self.tree_hash,
                token="ghs_secret",
                repo_dir=self.repo,
                require_ui_app=False,
                api_base=srv.api_base,
            )
            self.assertFalse(ok_missing_runtime)

        # If macos-snapshots failed or skipped any required step, require_ui_app=True rejects it.
        for snap_conclusion, step_conclusion in [("failure", "failure"), ("success", "skipped")]:
            with self.subTest(snap=snap_conclusion, step=step_conclusion), _MockGitHubServer() as srv:
                self._register_valid_artifact_run(srv, ui_app=True)
                jobs_route = f"/repos/{self.repo_slug}/actions/runs/1001/jobs?per_page=100"
                srv.routes[jobs_route][1]["jobs"][-1] = {
                    "name": "macos-snapshots",
                    "status": "completed",
                    "conclusion": snap_conclusion,
                    "steps": [
                        {"name": step_name, "conclusion": step_conclusion}
                        for step_name in th.REQUIRED_SNAPSHOT_STEPS
                    ],
                }
                ok_bad_snap, _ = th.check_reuse(
                suite=MAC,
                    repo_slug=self.repo_slug,
                    tree_hash=self.tree_hash,
                    token="ghs_secret",
                    repo_dir=self.repo,
                    require_ui_app=True,
                    api_base=srv.api_base,
                )
                self.assertFalse(ok_bad_snap)

    def test_commit_fallback_accepts_push_but_never_pull_request_head_sha(self):
        art_name = th.artifact_name_for_suite_hash(MAC, self.tree_hash)
        for event, expected in [("pull_request", False), ("push", True)]:
            with self.subTest(event=event), _MockGitHubServer() as srv:
                srv.routes[f"/repos/{self.repo_slug}/actions/artifacts?name={art_name}&per_page=20"] = (
                    200,
                    {"total_count": 0, "artifacts": []},
                    {},
                )
                srv.routes[f"/repos/{self.repo_slug}/actions/workflows/softmax-mac.yml/runs?status=success&per_page=20"] = (
                    200,
                    {
                        "workflow_runs": [
                            {
                                "id": 3003,
                                "event": event,
                                "conclusion": "success",
                                "head_sha": self.c1,
                                "head_repository": {"full_name": self.repo_slug},
                            }
                        ]
                    },
                    {},
                )
                srv.routes[f"/repos/{self.repo_slug}/actions/runs/3003"] = (
                    200,
                    {
                        "id": 3003,
                        "status": "completed",
                        "conclusion": "success",
                        "path": th.WORKFLOW_PATHS[MAC],
                        "event": event,
                        "repository": {"full_name": self.repo_slug},
                        "head_repository": {"full_name": self.repo_slug},
                    },
                    {},
                )
                srv.routes[f"/repos/{self.repo_slug}/actions/runs/3003/jobs?per_page=100"] = (
                    200,
                    {
                        "jobs": _shard_jobs() + [{
                            "name": "macos-snapshots", "status": "completed", "conclusion": "success",
                            "steps": [{"name": step, "conclusion": "success"} for step in th.REQUIRED_SNAPSHOT_STEPS],
                        }]
                    },
                    {},
                )
                ok, _ = th.check_reuse(
                suite=MAC,
                    repo_slug=self.repo_slug,
                    tree_hash=self.tree_hash,
                    token="ghs_secret",
                    repo_dir=self.repo,
                    api_base=srv.api_base,
                )
                self.assertEqual(ok, expected)

    def test_missing_token_or_network_failure_fails_closed_via_cli(self):
        env = dict(os.environ)
        env.pop("GITHUB_TOKEN", None)
        res = subprocess.run(
            [
                sys.executable,
                str(ROOT / "scripts/ci/ci_tree_hash.py"),
                "check-reuse", "--suite", MAC,
                "--repo",
                self.repo_slug,
                "--tree-hash",
                self.tree_hash,
                "--repo-dir",
                str(self.repo),
                "--api-base",
                "http://127.0.0.1:1",
            ],
            env=env,
            capture_output=True,
            text=True,
            check=True,
        )
        self.assertEqual(res.stdout.strip(), "false")


class MainIntervalInputsTests(unittest.TestCase):
    def test_main_selector_and_its_tests_invalidate_native_tree(self):
        for path in ('scripts/ci/softmax_mac_main.py', 'scripts/ci/test_softmax_mac_main.py'):
            self.assertTrue(th.is_suite_tree_input(MAC, path), path)


if __name__ == "__main__":
    unittest.main()

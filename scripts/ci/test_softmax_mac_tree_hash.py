#!/usr/bin/env python3
"""Comprehensive unit tests for Softmax Mac deterministic tree-hash & merge_group reuse."""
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
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import softmax_mac_paths  # noqa: E402
import softmax_mac_tree_hash as th  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]


def _make_attestation_zip(payload: dict) -> bytes:
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        zf.writestr(th.ATTESTATION_FILENAME, json.dumps(payload))
    return buf.getvalue()


def _macos_steps(
    *,
    attestation: bool = True,
    xcframework: bool = False,
    ui_app: bool = True,
    runtime_host: bool = True,
) -> list[dict]:
    steps: list[dict] = []
    if runtime_host:
        steps.append({"name": th.RUNTIME_HOST_STEP_NAME, "conclusion": "success"})
    for name in th.REQUIRED_MACOS_STEPS:
        steps.append({
            "name": name,
            "conclusion": "success" if ui_app else "skipped",
        })
    steps.append({
        "name": th.XCFRAMEWORK_STEP_NAME,
        "conclusion": "success" if xcframework else "skipped",
    })
    if attestation:
        steps.append({"name": th.ATTESTATION_STEP_NAME, "conclusion": "success"})
    return steps


class _MockGitHubServer:
    """Two local HTTP servers simulating api.github.com and cross-origin blob storage."""

    def __init__(self):
        self.routes: dict[str, tuple[int, dict | bytes, dict[str, str]]] = {}
        self.blob_requests: list[dict[str, str]] = []
        self.api_requests: list[dict[str, str]] = []
        parent = self

        class ApiHandler(BaseHTTPRequestHandler):
            def do_GET(self):
                parent.api_requests.append(
                    {"path": self.path, "auth": self.headers.get("Authorization", "")}
                )
                entry = parent.routes.get(self.path)
                if entry is None:
                    self.send_response(404)
                    self.end_headers()
                    self.wfile.write(b'{"message":"not found"}')
                    return
                status, body, extra_headers = entry
                self.send_response(status)
                for k, v in extra_headers.items():
                    self.send_header(k, v)
                if isinstance(body, dict):
                    raw = json.dumps(body).encode("utf-8")
                    self.send_header("Content-Type", "application/json")
                else:
                    raw = body
                self.end_headers()
                self.wfile.write(raw)

            def log_message(self, fmt, *args):
                return

        class BlobHandler(BaseHTTPRequestHandler):
            def do_GET(self):
                auth = self.headers.get("Authorization", "")
                parent.blob_requests.append({"path": self.path, "auth": auth})
                # Simulate Azure Blob Storage rejecting leaked GitHub Bearer tokens!
                if auth:
                    self.send_response(400)
                    self.end_headers()
                    self.wfile.write(b"AuthenticationFailed: Authorization header not allowed")
                    return
                entry = parent.routes.get(f"blob:{self.path}")
                if entry is None:
                    self.send_response(404)
                    self.end_headers()
                    return
                status, body, extra_headers = entry
                self.send_response(status)
                for k, v in extra_headers.items():
                    self.send_header(k, v)
                self.end_headers()
                self.wfile.write(body if isinstance(body, bytes) else json.dumps(body).encode())

            def log_message(self, fmt, *args):
                return

        self.api_httpd = HTTPServer(("127.0.0.1", 0), ApiHandler)
        self.blob_httpd = HTTPServer(("127.0.0.1", 0), BlobHandler)
        self.api_base = f"http://127.0.0.1:{self.api_httpd.server_port}"
        self.blob_base = f"http://127.0.0.1:{self.blob_httpd.server_port}"
        self._t1 = threading.Thread(target=self.api_httpd.serve_forever, daemon=True)
        self._t2 = threading.Thread(target=self.blob_httpd.serve_forever, daemon=True)

    def __enter__(self):
        self._t1.start()
        self._t2.start()
        return self

    def __exit__(self, exc_type, exc, tb):
        self.api_httpd.shutdown()
        self.blob_httpd.shutdown()
        self.api_httpd.server_close()
        self.blob_httpd.server_close()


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
            self.assertTrue(th.is_tree_input(f), f)
        for prefix in softmax_mac_paths.PREFIXES:
            self.assertTrue(th.is_tree_input(prefix + "example.txt"), prefix)
        self.assertTrue(th.is_tree_input("apps/softmax-mac/Package.resolved"))
        self.assertTrue(th.is_tree_input("Package.resolved"))
        self.assertTrue(th.is_tree_input("spec/tests/Gemfile.lock"))
        self.assertTrue(th.is_tree_input("spec/tests/reference_cddl.py"))
        self.assertTrue(th.is_tree_input("spec/tests/reference_cddl.rb"))
        self.assertTrue(th.is_tree_input("docs/adr/0003-determinism-rules.md"))
        self.assertTrue(th.is_tree_input("spikes/cross-engine-hash/host-wasmtime/src/nancanon.rs"))
        self.assertTrue(th.is_tree_input("crates/coglet-runtime/examples/qualify_apple_guest.rs"))
        self.assertTrue(th.is_tree_input("codegen/swift.py"))
        self.assertFalse(th.is_tree_input("docs/adr/0031.md"))
        self.assertTrue(th.is_tree_input("crates/coglet-hub/src/lib.rs"))
        self.assertFalse(th.is_tree_input(".github/workflows/wamr-platforms.yml"))

    def test_unrelated_commits_preserve_hash_while_mac_edits_and_modes_change_it(self):
        h0 = th.compute_tree_hash(self.repo, "HEAD")
        self.assertRegex(h0, r"^[0-9a-f]{64}$")

        # Unrelated docs and other workflow commits must NOT alter the hash.
        self._write("docs/plan.md", "# plan v2\n")
        self._write("crates/coglet-cli/src/lib.rs", "pub fn cli() {}\n")
        self._write(".github/workflows/swift.yml", "name: swift\n")
        self.git("add", ".")
        self.git("commit", "-m", "unrelated")
        h_unrelated = th.compute_tree_hash(self.repo, "HEAD")
        self.assertEqual(h0, h_unrelated)

        # Changing file content in apps/softmax-mac MUST alter the hash.
        self._write("apps/softmax-mac/Sources/App.swift", "struct App { let x = 1 }\n")
        self.git("add", ".")
        self.git("commit", "-m", "mac edit")
        h_edited = th.compute_tree_hash(self.repo, "HEAD")
        self.assertNotEqual(h0, h_edited)

        # Changing executable mode bit (100644 -> 100755) without changing blob content MUST alter hash.
        script = self._write("apps/softmax-mac/scripts/run.sh", "#!/bin/sh\necho hi\n", executable=False)
        self.git("add", ".")
        self.git("commit", "-m", "add script non-exec")
        h_non_exec = th.compute_tree_hash(self.repo, "HEAD")
        script.chmod(0o755)
        self.git("add", ".")
        self.git("commit", "-m", "chmod +x")
        h_exec = th.compute_tree_hash(self.repo, "HEAD")
        self.assertNotEqual(h_non_exec, h_exec)

        # Unusual filenames (spaces & newlines) are hashed losslessly.
        self._write("apps/softmax-mac/Sources/with space\nand newline.swift", "let y = 2\n")
        self.git("add", ".")
        self.git("commit", "-m", "unusual filename")
        h_unusual = th.compute_tree_hash(self.repo, "HEAD")
        self.assertNotEqual(h_exec, h_unusual)

    def test_hub_non_build_edits_preserve_hash_but_helper_edits_invalidate(self):
        excluded = [
            "crates/coglet-hub/tests/build_compiled.rs",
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
        previous = th.compute_tree_hash(self.repo, "HEAD")
        for path in excluded + included:
            with self.subTest(path=path):
                selected = path in included
                self.assertEqual(th.is_tree_input(path), selected)
                self._write(path, "changed\n")
                self.git("add", ".")
                self.git("commit", "-m", "edit " + path)
                current = th.compute_tree_hash(self.repo, "HEAD")
                self.assertEqual(previous == current, not selected)
                previous = current

    def test_real_checkout_computes_nonempty_hash(self):
        real_hash = th.compute_tree_hash(ROOT, "HEAD")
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
                th.compute_tree_hash(repo, "HEAD")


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
        self.tree_hash = th.compute_tree_hash(self.repo, self.c1)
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
        workflow_path: str = th.WORKFLOW_PATH,
        xcframework: bool = False,
        ui_app: bool = True,
        runtime_host: bool = True,
        attestation_tree_hash: str | None = None,
        attestation_run_id: int | None = None,
    ):
        art_name = th.artifact_name_for_hash(self.tree_hash)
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
                "tree_hash": attestation_tree_hash or self.tree_hash,
                "checked_out_sha": self.c1,
                "event_name": "pull_request",
                "ui_app": ui_app,
                "xcframework": xcframework,
                "universal": False,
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
                    {
                        "name": "macos",
                        "status": "completed",
                        "conclusion": macos_conclusion,
                        "steps": _macos_steps(
                            attestation=True,
                            xcframework=xcframework,
                            ui_app=ui_app,
                            runtime_host=runtime_host,
                        ),
                    },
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
                repo_slug=self.repo_slug,
                tree_hash=self.tree_hash,
                token="ghs_secret",
                repo_dir=self.repo,
                current_run_id="1001",
                api_base=srv.api_base,
            )
            self.assertFalse(ok)

        # 2. Expired artifact is rejected.
        art_name = th.artifact_name_for_hash(self.tree_hash)
        with _MockGitHubServer() as srv:
            self._register_valid_artifact_run(srv, run_id=1001)
            srv.routes[f"/repos/{self.repo_slug}/actions/artifacts?name={art_name}&per_page=20"][1][
                "artifacts"
            ][0]["expired"] = True
            ok, _ = th.check_reuse(
                repo_slug=self.repo_slug,
                tree_hash=self.tree_hash,
                token="ghs_secret",
                repo_dir=self.repo,
                api_base=srv.api_base,
            )
            self.assertFalse(ok)

        # 3. Missing REQUIRED_MACOS_STEPS or ATTESTATION_STEP_NAME is rejected.
        for missing_step in (th.REQUIRED_MACOS_STEPS[0], th.ATTESTATION_STEP_NAME):
            with self.subTest(missing_step=missing_step), _MockGitHubServer() as srv:
                self._register_valid_artifact_run(srv, run_id=1001)
                jobs_route = f"/repos/{self.repo_slug}/actions/runs/1001/jobs?per_page=100"
                steps = srv.routes[jobs_route][1]["jobs"][0]["steps"]
                srv.routes[jobs_route][1]["jobs"][0]["steps"] = [
                    s for s in steps if s["name"] != missing_step
                ]
                ok, _ = th.check_reuse(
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
            expected_tree_hash=self.tree_hash,
            expected_run_id=1001,
            require_xcframework=False,
        )
        self.assertFalse(ok_bomb)
        self.assertIn("size cap", reason)

        # 5. Same-host https -> http scheme downgrade strips Authorization header.
        handler = th.StripCrossOriginAuthRedirectHandler()
        orig_req = th.urllib.request.Request(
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
                repo_slug=self.repo_slug,
                tree_hash=self.tree_hash,
                token="ghs_secret",
                repo_dir=self.repo,
                require_ui_app=True,
                api_base=srv.api_base,
            )
            self.assertFalse(ok_ui_required)

            # Even if job steps were forged to look like ui_app=True, payload ui_app=False is rejected.
            jobs_route = f"/repos/{self.repo_slug}/actions/runs/1001/jobs?per_page=100"
            srv.routes[jobs_route][1]["jobs"][0]["steps"] = _macos_steps(
                attestation=True, xcframework=False, ui_app=True, runtime_host=True
            )
            ok_forged_steps, _ = th.check_reuse(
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
                srv.routes[jobs_route][1]["jobs"][1] = {
                    "name": "macos-snapshots",
                    "status": "completed",
                    "conclusion": snap_conclusion,
                    "steps": [
                        {"name": step_name, "conclusion": step_conclusion}
                        for step_name in th.REQUIRED_SNAPSHOT_STEPS
                    ],
                }
                ok_bad_snap, _ = th.check_reuse(
                    repo_slug=self.repo_slug,
                    tree_hash=self.tree_hash,
                    token="ghs_secret",
                    repo_dir=self.repo,
                    require_ui_app=True,
                    api_base=srv.api_base,
                )
                self.assertFalse(ok_bad_snap)

    def test_commit_fallback_accepts_push_but_never_pull_request_head_sha(self):
        art_name = th.artifact_name_for_hash(self.tree_hash)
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
                        "path": th.WORKFLOW_PATH,
                        "event": event,
                        "repository": {"full_name": self.repo_slug},
                        "head_repository": {"full_name": self.repo_slug},
                    },
                    {},
                )
                srv.routes[f"/repos/{self.repo_slug}/actions/runs/3003/jobs?per_page=100"] = (
                    200,
                    {
                        "jobs": [
                            {
                                "name": "macos",
                                "status": "completed",
                                "conclusion": "success",
                                "steps": [
                                    {"name": step_name, "conclusion": "success"}
                                    for step_name in th.LEGACY_COMBINED_MACOS_STEPS
                                ],
                            }
                        ]
                    },
                    {},
                )
                ok, _ = th.check_reuse(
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
                str(ROOT / "scripts/ci/softmax_mac_tree_hash.py"),
                "check-reuse",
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


if __name__ == "__main__":
    unittest.main()

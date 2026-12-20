#!/usr/bin/env python3
"""Comprehensive unit tests for Rust & Conformance deterministic tree-hash & merge_group reuse."""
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
import ci_tree_hash as cth  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]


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


def _make_attestation_zip(payload: dict) -> bytes:
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        zf.writestr(cth.ATTESTATION_FILENAME, json.dumps(payload))
    return buf.getvalue()


def _rust_jobs(*, attestation: bool = True, skipped_leg: str = "") -> list[dict]:
    jobs = []
    for name in cth.REQUIRED_RUST_JOBS:
        steps = []
        if name == "rust" and attestation:
            steps.append({"name": cth.ATTESTATION_STEP_NAMES["rust"], "conclusion": "success"})
        jobs.append({
            "name": name,
            "status": "completed",
            "conclusion": "skipped" if name == skipped_leg else "success",
            "steps": steps,
        })
    return jobs


def _conformance_jobs(
    *,
    attestation: bool = True,
    executed: bool = True,
    swift_conclusion: str = "success",
) -> list[dict]:
    steps = [
        {
            "name": name,
            "conclusion": "success" if executed else "skipped",
        }
        for name in cth.REQUIRED_CONFORMANCE_STEPS
    ]
    if attestation:
        steps.append({"name": cth.ATTESTATION_STEP_NAMES["conformance"], "conclusion": "success"})
    return [
        {"name": "changes", "status": "completed", "conclusion": "success", "steps": []},
        {"name": "swift-codegen", "status": "completed", "conclusion": swift_conclusion, "steps": []},
        {"name": "conformance", "status": "completed", "conclusion": "success", "steps": steps},
    ]


class SuiteTreeHashDeterminismTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.repo = Path(self.tmp.name)
        self.git("init", "-b", "main")
        self.git("config", "user.email", "ci@example.invalid")
        self.git("config", "user.name", "CI Fixture")
        self._write("crates/coglet-types/src/lib.rs", "pub struct T;\n")
        self._write("conformance/run", "#!/bin/sh\n", executable=True)
        self._write("apps/softmax-mac/Sources/App.swift", "struct App {}\n")
        self._write("docs/notes.md", "# notes\n")
        self.git("add", ".")
        self.git("commit", "-m", "initial")

    def git(self, *args: str) -> str:
        return subprocess.check_output(["git", "-C", str(self.repo), *args], text=True).strip()

    def _write(self, rel: str, content: str, executable: bool = False) -> Path:
        p = self.repo / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(content, encoding="utf-8")
        if executable:
            p.chmod(0o755)
        return p

    def test_domain_separation_and_skip_safe_invariance(self):
        h_rust_0 = cth.compute_suite_tree_hash(self.repo, "rust", "HEAD")
        h_conf_0 = cth.compute_suite_tree_hash(self.repo, "conformance", "HEAD")
        self.assertRegex(h_rust_0, r"^[0-9a-f]{64}$")
        self.assertRegex(h_conf_0, r"^[0-9a-f]{64}$")
        self.assertNotEqual(h_rust_0, h_conf_0)

        # Docs-only and Softmax Mac CI workflow edits preserve both rust & conformance hashes.
        self._write("docs/notes.md", "# updated notes\n")
        self._write(".repopt/repo-loop.yaml", "max_parallel: 4\n")
        self._write(".github/workflows/softmax-mac.yml", "name: Softmax Mac\n")
        self.git("add", ".")
        self.git("commit", "-m", "docs and mac ci")
        self.assertEqual(cth.compute_suite_tree_hash(self.repo, "rust", "HEAD"), h_rust_0)
        self.assertEqual(cth.compute_suite_tree_hash(self.repo, "conformance", "HEAD"), h_conf_0)

        # Standalone surfaces/ edit skips both rust and conformance.
        self._write("surfaces/face-mac/Face.swift", "struct Face {}\n")
        self.git("add", ".")
        self.git("commit", "-m", "face surface")
        self.assertEqual(cth.compute_suite_tree_hash(self.repo, "rust", "HEAD"), h_rust_0)
        self.assertEqual(cth.compute_suite_tree_hash(self.repo, "conformance", "HEAD"), h_conf_0)

        # Pure Mac UI edit skips both rust and conformance; Surface fixture invalidates conformance.
        self._write("apps/softmax-mac/Sources/App.swift", "struct App { let v = 2 }\n")
        self.git("add", ".")
        self.git("commit", "-m", "mac app")
        self.assertEqual(cth.compute_suite_tree_hash(self.repo, "rust", "HEAD"), h_rust_0)
        self.assertEqual(cth.compute_suite_tree_hash(self.repo, "conformance", "HEAD"), h_conf_0)
        self._write("apps/softmax-mac/Surface/catalog.v1.json", "{\"v\": 2}\n")
        self.git("add", ".")
        self.git("commit", "-m", "mac surface catalog")
        self.assertEqual(cth.compute_suite_tree_hash(self.repo, "rust", "HEAD"), h_rust_0)
        h_conf_mac = cth.compute_suite_tree_hash(self.repo, "conformance", "HEAD")
        self.assertNotEqual(h_conf_mac, h_conf_0)

        # crates/ edit changes BOTH rust and conformance.
        self._write("crates/coglet-types/src/lib.rs", "pub struct T(pub u32);\n")
        self.git("add", ".")
        self.git("commit", "-m", "crate change")
        self.assertNotEqual(cth.compute_suite_tree_hash(self.repo, "rust", "HEAD"), h_rust_0)
        self.assertNotEqual(cth.compute_suite_tree_hash(self.repo, "conformance", "HEAD"), h_conf_mac)

    def test_standalone_rust_sources_invalidate_audit_reuse(self):
        for prefix in (
            "apps/softmax-mac/HubTransport/",
            "apps/softmax-mac/Surface/runtime-probe/",
            "surfaces/example/",
            "docs/example/",
            ".repopt/example/",
        ):
            path = prefix + "src/lib.rs"
            self._write(path, "pub struct Before;\n")
            self.git("add", ".")
            self.git("commit", "-m", "standalone source")
            before = cth.compute_suite_tree_hash(self.repo, "rust", "HEAD")
            self._write(path, "pub struct After;\n")
            self.git("add", ".")
            self.git("commit", "-m", "change standalone source")
            with self.subTest(path=path):
                self.assertNotEqual(cth.compute_suite_tree_hash(self.repo, "rust", "HEAD"), before)

    def test_real_checkout_computes_distinct_hashes(self):
        h_rust = cth.compute_suite_tree_hash(ROOT, "rust", "HEAD")
        h_conf = cth.compute_suite_tree_hash(ROOT, "conformance", "HEAD")
        self.assertRegex(h_rust, r"^[0-9a-f]{64}$")
        self.assertRegex(h_conf, r"^[0-9a-f]{64}$")
        self.assertNotEqual(h_rust, h_conf)


class SuiteReuseVerificationTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.repo = Path(self.tmp.name)
        subprocess.run(["git", "-C", str(self.repo), "init", "-qb", "main"], check=True)
        subprocess.run(["git", "-C", str(self.repo), "config", "user.email", "ci@example.invalid"], check=True)
        subprocess.run(["git", "-C", str(self.repo), "config", "user.name", "CI"], check=True)
        (self.repo / "crates/coglet-types").mkdir(parents=True)
        (self.repo / "crates/coglet-types/lib.rs").write_text("pub fn x() {}\n")
        subprocess.run(["git", "-C", str(self.repo), "add", "."], check=True)
        subprocess.run(["git", "-C", str(self.repo), "commit", "-qm", "c1"], check=True)
        self.c1 = subprocess.check_output(["git", "-C", str(self.repo), "rev-parse", "HEAD"], text=True).strip()
        self.repo_slug = "softmax-universe/coglet"
        self.rust_hash = cth.compute_suite_tree_hash(self.repo, "rust", self.c1)
        self.conf_hash = cth.compute_suite_tree_hash(self.repo, "conformance", self.c1)

    def _register_suite_artifact_run(
        self,
        srv: _MockGitHubServer,
        suite: str,
        *,
        run_id: int = 5001,
        repo_id: int = 42,
        head_repo_id: int = 42,
        head_repo_full_name: str = "softmax-universe/coglet",
        workflow_path: str | None = None,
        run_conclusion: str = "success",
        jobs: list[dict] | None = None,
        payload_suite: str | None = None,
        payload_hash: str | None = None,
        payload_run_id: int | None = None,
    ):
        tree_hash = self.rust_hash if suite == "rust" else self.conf_hash
        art_name = cth.artifact_name_for_suite_hash(suite, tree_hash)
        srv.routes[f"/repos/{self.repo_slug}/actions/artifacts?name={art_name}&per_page=20"] = (
            200,
            {
                "total_count": 1,
                "artifacts": [
                    {
                        "id": 8001,
                        "name": art_name,
                        "size_in_bytes": 240,
                        "expired": False,
                        "archive_download_url": f"{srv.api_base}/repos/{self.repo_slug}/actions/artifacts/8001/zip",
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
        srv.routes[f"/repos/{self.repo_slug}/actions/artifacts/8001/zip"] = (
            302,
            b"",
            {"Location": f"{srv.blob_base}/sas/ci-8001.zip"},
        )
        srv.routes["blob:/sas/ci-8001.zip"] = (
            200,
            _make_attestation_zip(
                {
                    "schema": 1,
                    "suite": payload_suite or suite,
                    "tree_hash": payload_hash or tree_hash,
                    "checked_out_sha": self.c1,
                    "event_name": "pull_request",
                    "run_id": str(payload_run_id if payload_run_id is not None else run_id),
                    "run_attempt": "1",
                }
            ),
            {},
        )
        srv.routes[f"/repos/{self.repo_slug}/actions/runs/{run_id}"] = (
            200,
            {
                "id": run_id,
                "status": "completed",
                "conclusion": run_conclusion,
                "path": workflow_path or cth.WORKFLOW_PATHS[suite],
                "event": "pull_request",
                "repository": {"full_name": self.repo_slug},
                "head_repository": {"full_name": head_repo_full_name},
            },
            {},
        )
        default_jobs = _rust_jobs() if suite == "rust" else _conformance_jobs()
        srv.routes[f"/repos/{self.repo_slug}/actions/runs/{run_id}/jobs?per_page=100"] = (
            200,
            {"jobs": jobs if jobs is not None else default_jobs},
            {},
        )
        srv.routes[f"/repos/{self.repo_slug}/actions/workflows/{suite}.yml/runs?status=success&per_page=20"] = (
            200,
            {"workflow_runs": []},
            {},
        )

    def test_valid_rust_and_conformance_attestations_reuse(self):
        for suite, tree_hash in (("rust", self.rust_hash), ("conformance", self.conf_hash)):
            with self.subTest(suite=suite), _MockGitHubServer() as srv:
                self._register_suite_artifact_run(srv, suite)
                ok, msg = cth.check_reuse(
                    suite=suite,
                    repo_slug=self.repo_slug,
                    tree_hash=tree_hash,
                    token="ghs_token",
                    repo_dir=self.repo,
                    current_run_id="9999",
                    api_base=srv.api_base,
                )
                self.assertTrue(ok, msg)
                self.assertEqual(srv.blob_requests[0]["auth"], "")

    def test_rejects_forks_reusable_caller_workflows_skipped_legs_and_cross_suite_spoofs(self):
        # 1. Rust rejects fork, unrelated workflow path, skipped leg, wrong suite.
        for label, kwargs in [
            ("fork_id", {"head_repo_id": 777}),
            ("fork_name", {"head_repo_full_name": "fork/coglet"}),
            ("stability_caller", {"workflow_path": ".github/workflows/stability.yml"}),
            ("skipped_memory_leg", {"jobs": _rust_jobs(skipped_leg="memory")}),
            ("skipped_rust_e2e_leg", {"jobs": _rust_jobs(skipped_leg="rust-e2e")}),
            ("skipped_rust_visualizer_leg", {"jobs": _rust_jobs(skipped_leg="rust-visualizer")}),
            ("skipped_r3_x86_leg", {"jobs": _rust_jobs(skipped_leg="transform-runtime-x86")}),
            ("cross_suite_payload", {"payload_suite": "conformance"}),
        ]:
            with self.subTest(suite="rust", case=label), _MockGitHubServer() as srv:
                self._register_suite_artifact_run(srv, "rust", **kwargs)
                ok, _ = cth.check_reuse(
                    suite="rust",
                    repo_slug=self.repo_slug,
                    tree_hash=self.rust_hash,
                    token="ghs_token",
                    repo_dir=self.repo,
                    current_run_id="9999",
                    api_base=srv.api_base,
                )
                self.assertFalse(ok, label)

        # 2. Conformance rejects stability.yml caller, skipped steps, failed swift-codegen.
        for label, kwargs in [
            ("stability_caller", {"workflow_path": ".github/workflows/stability.yml"}),
            ("skipped_conformance_steps", {"jobs": _conformance_jobs(executed=False)}),
            ("failed_swift_codegen", {"jobs": _conformance_jobs(swift_conclusion="failure")}),
            ("cross_suite_payload", {"payload_suite": "rust"}),
        ]:
            with self.subTest(suite="conformance", case=label), _MockGitHubServer() as srv:
                self._register_suite_artifact_run(srv, "conformance", **kwargs)
                ok, _ = cth.check_reuse(
                    suite="conformance",
                    repo_slug=self.repo_slug,
                    tree_hash=self.conf_hash,
                    token="ghs_token",
                    repo_dir=self.repo,
                    current_run_id="9999",
                    api_base=srv.api_base,
                )
                self.assertFalse(ok, label)

    def test_commit_fallback_accepts_push_only_when_suite_steps_actually_executed(self):
        art_name = cth.artifact_name_for_suite_hash("conformance", self.conf_hash)
        for event, executed, expected in [
            ("pull_request", True, False),
            ("push", False, False),
            ("push", True, True),
        ]:
            with self.subTest(event=event, executed=executed), _MockGitHubServer() as srv:
                srv.routes[f"/repos/{self.repo_slug}/actions/artifacts?name={art_name}&per_page=20"] = (
                    200,
                    {"total_count": 0, "artifacts": []},
                    {},
                )
                srv.routes[f"/repos/{self.repo_slug}/actions/workflows/conformance.yml/runs?status=success&per_page=20"] = (
                    200,
                    {
                        "workflow_runs": [
                            {
                                "id": 6006,
                                "event": event,
                                "conclusion": "success",
                                "head_sha": self.c1,
                                "head_repository": {"full_name": self.repo_slug},
                            }
                        ]
                    },
                    {},
                )
                srv.routes[f"/repos/{self.repo_slug}/actions/runs/6006"] = (
                    200,
                    {
                        "id": 6006,
                        "status": "completed",
                        "conclusion": "success",
                        "path": cth.WORKFLOW_PATHS["conformance"],
                        "event": event,
                        "repository": {"full_name": self.repo_slug},
                        "head_repository": {"full_name": self.repo_slug},
                    },
                    {},
                )
                srv.routes[f"/repos/{self.repo_slug}/actions/runs/6006/jobs?per_page=100"] = (
                    200,
                    {"jobs": _conformance_jobs(attestation=False, executed=executed)},
                    {},
                )
                ok, _ = cth.check_reuse(
                    suite="conformance",
                    repo_slug=self.repo_slug,
                    tree_hash=self.conf_hash,
                    token="ghs_token",
                    repo_dir=self.repo,
                    api_base=srv.api_base,
                )
                self.assertEqual(ok, expected)

    def test_rust_inline_attestation_writer_matches_ci_tree_hash_schema(self):
        rust_wf = (ROOT / ".github/workflows/rust-deep.yml").read_text()
        block = rust_wf.split("- name: Record verified Rust CI input tree\n", 1)[1]
        shell = block.split("        run: |\n", 1)[1].split("\n      - ", 1)[0]
        script = "\n".join(line[10:] for line in shell.splitlines())
        with tempfile.TemporaryDirectory() as tmp:
            env = {
                **os.environ,
                "RUNNER_TEMP": tmp,
                "TREE_HASH": self.rust_hash,
                "CHECKED_OUT_SHA": self.c1,
                "EVENT_NAME": "pull_request",
                "RUN_ID": "7788",
                "RUN_ATTEMPT": "2",
            }
            subprocess.run(["bash", "-e", "-c", script], env=env, check=True)
            inline_file = Path(tmp) / "ci-verified-rust" / "attestation.json"
            cli_file = Path(tmp) / "cli-attestation.json"
            cth.write_attestation(
                cli_file,
                suite="rust",
                tree_hash=self.rust_hash,
                checked_out_sha=self.c1,
                event_name="pull_request",
                run_id="7788",
                run_attempt="2",
            )
            self.assertEqual(inline_file.read_text(), cli_file.read_text())

    def test_conformance_gate_shell_enforces_merge_group_invariants(self):
        conf_wf = (ROOT / ".github/workflows/conformance-deep.yml").read_text()
        block = conf_wf.split("- name: Require path classification and verify reuse invariants\n", 1)[1]
        shell = block.split("        run: |\n", 1)[1].split("\n      - ", 1)[0]
        raw_script = "\n".join(line[10:] for line in shell.splitlines())

        def run_gate(
            changes_result="success",
            run_conf="true",
            reuse="false",
            event="pull_request",
            workflow="conformance",
        ) -> tuple[int, str]:
            with tempfile.TemporaryDirectory() as tmp:
                out = Path(tmp) / "output"
                script = (
                    raw_script.replace("${{ needs.changes.result }}", changes_result)
                    .replace("${{ needs.changes.outputs.conformance }}", run_conf)
                    .replace("${{ needs.changes.outputs.reuse-verified }}", reuse)
                    .replace("${{ github.event_name }}", event)
                    .replace("${{ github.workflow }}", workflow)
                )
                res = subprocess.run(
                    ["bash", "-e", "-c", script],
                    env={**os.environ, "GITHUB_OUTPUT": str(out)},
                    capture_output=True,
                    text=True,
                )
                return res.returncode, out.read_text() if out.exists() else ""

        self.assertEqual(run_gate(), (0, "run=true\n"))
        self.assertEqual(run_gate(run_conf="false", reuse="false"), (0, "run=false\n"))
        self.assertEqual(
            run_gate(run_conf="true", reuse="true", event="merge_group", workflow="conformance"),
            (0, "run=false\n"),
        )
        # Disallowed states fail closed.
        self.assertNotEqual(run_gate(changes_result="failure")[0], 0)
        self.assertNotEqual(run_gate(run_conf="true", reuse="true", event="pull_request")[0], 0)
        self.assertNotEqual(run_gate(run_conf="true", reuse="true", event="merge_group", workflow="stability")[0], 0)
        self.assertNotEqual(run_gate(run_conf="false", reuse="true", event="merge_group")[0], 0)


if __name__ == "__main__":
    unittest.main()

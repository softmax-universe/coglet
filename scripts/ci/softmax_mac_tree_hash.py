#!/usr/bin/env python3
"""Deterministic tree digest and fail-closed merge_group reuse check for Softmax Mac CI.

When a pull request touching `apps/softmax-mac` (or other `softmax_mac_paths.py`
inputs) passes `Softmax Mac / macos`, the end of `macos` (`if: success()`)
uploads a tiny attestation artifact keyed by the SHA-256 digest of all tracked
Softmax-Mac-relevant entries in the checked-out Git tree (`mode`, `type`,
`blob/object oid`, and exact NUL-delimited path).

When that PR enters `merge_group` — even if unrelated docs, Hub, Go, or other
workflow commits landed on `main` meanwhile — `changes` computes the same
deterministic digest on the `merge_group` commit and checks whether an earlier
completed `conclusion == 'success'` run of `.github/workflows/softmax-mac.yml`
in the same repository already passed `macos` on that exact input digest.

Security & fail-closed guarantees:
- Any Git, network, HTTP, timeout, ZIP, JSON, or schema error logs a diagnostic
  to stderr and returns `"false"` (forcing a full `macos` build).
- Only same-repository (`head_repository == repository`) completed `success`
  runs of `.github/workflows/softmax-mac.yml` where job `macos` itself finished
  with `conclusion == 'success'` (never `skipped`) and passed its core native
  build/test/release-audit steps are trusted.
- Fork PR runs are unconditionally rejected.
- In the commit-SHA fallback path, `pull_request` runs are never matched by
  `run.head_sha` (because `pull_request` checks out `refs/pull/<N>/merge`, not
  `head_sha`); `pull_request` runs are matched strictly via the attestation
  artifact recorded from the actual checked-out tree inside `macos`.
"""
from __future__ import annotations

import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import urllib.error
import urllib.parse
import urllib.request
import zipfile

from softmax_mac_paths import is_mac_path

WORKFLOW_PATH = ".github/workflows/softmax-mac.yml"
ARTIFACT_PREFIX = "Softmax-mac-verified-"
ATTESTATION_FILENAME = "attestation.json"
ATTESTATION_SCHEMA = 1
DOMAIN_SEPARATOR = b"softmax-mac-tree-v1\0"
MAX_ATTESTATION_BYTES = 65536
HEX64_RE = re.compile(r"^[0-9a-f]{64}$")
HEX_OID_RE = re.compile(r"^[0-9a-f]{40}([0-9a-f]{24})?$")

# Direct non-Rust scripts and lockfiles invoked by `.github/workflows/softmax-mac.yml`
# steps in addition to `softmax_mac_paths.py` (`is_mac_path`).
EXTRA_TREE_PREFIXES = (
    "conformance/softmax_app_settings_safety/",
)
EXTRA_TREE_FILES = frozenset({
    "conformance/wire.py",
    "codegen/cddl.py",
    "codegen/swift.py",
    "spec/tests/Gemfile",
    "spec/tests/Gemfile.lock",
    "spec/tests/reference_cddl.py",
    "spec/tests/reference_cddl.rb",
    "docs/adr/0003-determinism-rules.md",
    "spikes/cross-engine-hash/host-wasmtime/src/nancanon.rs",
    "crates/coglet-runtime/examples/qualify_apple_guest.rs",
})

REQUIRED_MACOS_STEPS = (
    "Build and test app (unit bundles)",
    "Release excludes private app wire proof",
)
LEGACY_COMBINED_MACOS_STEPS = (
    "Build and test app (unit + UI smoke)",
    "Release excludes private app wire proof",
    "Compare reviewed native snapshots and build HTML side-by-sides",
)
REQUIRED_SNAPSHOT_STEPS = (
    "Build and test app (UI smoke)",
    "Compare reviewed native snapshots and build HTML side-by-sides",
)
RUNTIME_HOST_STEP_NAME = (
    "RuntimeHostTests + HelperCrashRecoveryTests (cogletd helper socket, speech echo, guest trap, SIGKILL)"
)
ATTESTATION_STEP_NAME = "Record verified Softmax Mac input tree"
XCFRAMEWORK_STEP_NAME = "Rebuild distributable runtime without fault-injection hooks"


def is_tree_input(path: str) -> bool:
    """Return True iff `path` can affect the `Softmax Mac / macos` job."""
    if not path:
        return False
    if is_mac_path(path):
        return True
    if path in EXTRA_TREE_FILES or path.startswith(EXTRA_TREE_PREFIXES):
        return True
    if path == "Package.resolved" or path.endswith("/Package.resolved"):
        return True
    return False


def artifact_name_for_hash(tree_hash: str) -> str:
    if not HEX64_RE.fullmatch(tree_hash):
        raise ValueError(f"invalid tree hash: {tree_hash!r}")
    return f"{ARTIFACT_PREFIX}{tree_hash}"


def compute_tree_hash(repo: Path, rev: str = "HEAD") -> str:
    """Compute deterministic SHA-256 over all Softmax-Mac-relevant git tree entries at `rev`."""
    if not rev or rev.startswith("-"):
        raise ValueError(f"invalid git revision: {rev!r}")
    res = subprocess.run(
        ["git", "-C", str(repo), "ls-tree", "-r", "--full-tree", "-z", rev],
        capture_output=True,
        check=False,
    )
    if res.returncode != 0:
        stderr = res.stderr.decode("utf-8", errors="replace").strip()
        raise RuntimeError(f"git ls-tree failed for {rev!r}: {stderr}")

    matched: list[tuple[bytes, str, str, str]] = []
    for raw_entry in res.stdout.split(b"\0"):
        if not raw_entry:
            continue
        if b"\t" not in raw_entry:
            raise ValueError(f"malformed git ls-tree entry: {raw_entry!r}")
        header_bytes, raw_path = raw_entry.split(b"\t", 1)
        parts = header_bytes.decode("ascii").split(" ")
        if len(parts) != 3:
            raise ValueError(f"malformed git ls-tree header: {header_bytes!r}")
        mode, obj_type, oid = parts
        if not HEX_OID_RE.fullmatch(oid):
            raise ValueError(f"invalid git object id: {oid!r}")
        decoded_path = raw_path.decode("utf-8", errors="surrogateescape")
        if is_tree_input(decoded_path):
            matched.append((raw_path, mode, obj_type, oid))

    if not matched:
        raise ValueError(f"no Softmax Mac input files matched in git tree {rev!r}")

    matched.sort(key=lambda item: item[0])
    digest = hashlib.sha256(DOMAIN_SEPARATOR)
    for raw_path, mode, obj_type, oid in matched:
        digest.update(f"{mode} {obj_type} {oid}\t".encode("ascii"))
        digest.update(raw_path)
        digest.update(b"\0")
    return digest.hexdigest()


def commit_exists(repo: Path, rev: str) -> bool:
    if not rev or not HEX_OID_RE.fullmatch(rev):
        return False
    res = subprocess.run(
        ["git", "-C", str(repo), "cat-file", "-e", f"{rev}^{{tree}}"],
        capture_output=True,
        check=False,
    )
    return res.returncode == 0


def write_attestation(
    output: Path,
    *,
    tree_hash: str,
    checked_out_sha: str,
    event_name: str,
    xcframework: bool,
    universal: bool,
    run_id: str,
    run_attempt: str,
    ui_app: bool = True,
) -> dict:
    if not HEX64_RE.fullmatch(tree_hash):
        raise ValueError(f"invalid tree hash: {tree_hash!r}")
    if not HEX_OID_RE.fullmatch(checked_out_sha):
        raise ValueError(f"invalid commit sha: {checked_out_sha!r}")
    if not str(run_id).isdigit():
        raise ValueError(f"invalid run_id: {run_id!r}")
    payload = {
        "schema": ATTESTATION_SCHEMA,
        "tree_hash": tree_hash,
        "checked_out_sha": checked_out_sha,
        "event_name": event_name,
        "ui_app": bool(ui_app),
        "xcframework": bool(xcframework),
        "universal": bool(universal),
        "run_id": str(run_id),
        "run_attempt": str(run_attempt),
    }
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(json.dumps(payload, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    return payload


class StripCrossOriginAuthRedirectHandler(urllib.request.HTTPRedirectHandler):
    """Strip Authorization header when GitHub redirects artifact downloads to blob storage."""

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        redirected = super().redirect_request(req, fp, code, msg, headers, newurl)
        if redirected is None:
            return None
        orig = urllib.parse.urlsplit(req.full_url)
        new = urllib.parse.urlsplit(newurl)
        if (orig.scheme.lower(), orig.netloc.lower()) != (
            new.scheme.lower(),
            new.netloc.lower(),
        ):
            redirected.headers.pop("Authorization", None)
            redirected.unredirected_hdrs.pop("Authorization", None)
        return redirected


class GitHubActionsClient:
    def __init__(self, api_base: str, token: str, timeout: float = 15.0):
        self.api_base = api_base.rstrip("/")
        self.token = token
        self.timeout = timeout
        self._opener = urllib.request.build_opener(StripCrossOriginAuthRedirectHandler())

    def _headers(self, accept: str) -> dict[str, str]:
        return {
            "Authorization": f"Bearer {self.token}",
            "Accept": accept,
            "X-GitHub-Api-Version": "2022-11-28",
            "User-Agent": "coglet-softmax-mac-tree-hash/1.0",
        }

    def get_json(self, path_or_url: str) -> dict:
        url = (
            path_or_url
            if path_or_url.startswith(("http://", "https://"))
            else f"{self.api_base}/{path_or_url.lstrip('/')}"
        )
        req = urllib.request.Request(url, headers=self._headers("application/vnd.github+json"))
        with self._opener.open(req, timeout=self.timeout) as resp:
            raw = resp.read(2 * 1024 * 1024)
        data = json.loads(raw.decode("utf-8"))
        if not isinstance(data, dict):
            raise ValueError(f"expected JSON object from {url}")
        return data

    def get_zip_bytes(self, url: str, max_bytes: int = MAX_ATTESTATION_BYTES) -> bytes:
        req = urllib.request.Request(url, headers=self._headers("application/vnd.github+json"))
        with self._opener.open(req, timeout=self.timeout) as resp:
            data = resp.read(max_bytes + 1)
        if len(data) > max_bytes:
            raise ValueError(f"artifact zip exceeds {max_bytes} bytes")
        return data


def _step_succeeded(steps: list[dict], step_name: str) -> bool:
    return any(
        isinstance(step, dict)
        and step.get("name") == step_name
        and step.get("conclusion") == "success"
        for step in steps
    )


def verify_run_and_macos_job(
    client: GitHubActionsClient,
    *,
    repo_slug: str,
    run_id: int | str,
    current_run_id: str,
    require_xcframework: bool,
    require_attestation_step: bool,
    require_ui_app: bool = True,
) -> tuple[bool, str]:
    if current_run_id and str(run_id) == str(current_run_id):
        return False, f"run {run_id} is current run"

    run = client.get_json(f"/repos/{repo_slug}/actions/runs/{run_id}")
    if run.get("status") != "completed" or run.get("conclusion") != "success":
        return False, f"run {run_id} status={run.get('status')} conclusion={run.get('conclusion')}"
    if run.get("path") != WORKFLOW_PATH:
        return False, f"run {run_id} workflow path={run.get('path')!r}"
    base_repo = (run.get("repository") or {}).get("full_name")
    head_repo = (run.get("head_repository") or {}).get("full_name")
    if base_repo != repo_slug or head_repo != repo_slug:
        return False, f"run {run_id} repo mismatch base={base_repo!r} head={head_repo!r}"

    jobs_payload = client.get_json(f"/repos/{repo_slug}/actions/runs/{run_id}/jobs?per_page=100")
    jobs = jobs_payload.get("jobs")
    if not isinstance(jobs, list):
        return False, f"run {run_id} missing jobs list"
    macos_jobs = [j for j in jobs if isinstance(j, dict) and j.get("name") == "macos"]
    if len(macos_jobs) != 1:
        return False, f"run {run_id} expected 1 macos job, found {len(macos_jobs)}"
    macos_job = macos_jobs[0]
    if macos_job.get("status") != "completed" or macos_job.get("conclusion") != "success":
        return (
            False,
            f"run {run_id} macos job status={macos_job.get('status')} conclusion={macos_job.get('conclusion')}",
        )

    steps = macos_job.get("steps")
    if not isinstance(steps, list):
        return False, f"run {run_id} macos job missing steps"
    if require_ui_app:
        snapshot_jobs = [
            j for j in jobs if isinstance(j, dict) and j.get("name") == "macos-snapshots"
        ]
        if len(snapshot_jobs) == 1:
            for required_step in REQUIRED_MACOS_STEPS:
                if not _step_succeeded(steps, required_step):
                    return False, f"run {run_id} macos missing successful step {required_step!r}"
            snap_job = snapshot_jobs[0]
            if snap_job.get("status") != "completed" or snap_job.get("conclusion") != "success":
                return (
                    False,
                    f"run {run_id} macos-snapshots job status={snap_job.get('status')} conclusion={snap_job.get('conclusion')}",
                )
            snap_steps = snap_job.get("steps")
            if not isinstance(snap_steps, list):
                return False, f"run {run_id} macos-snapshots job missing steps"
            for required_snap_step in REQUIRED_SNAPSHOT_STEPS:
                if not _step_succeeded(snap_steps, required_snap_step):
                    return (
                        False,
                        f"run {run_id} macos-snapshots missing successful step {required_snap_step!r}",
                    )
        elif len(snapshot_jobs) == 0:
            # Backwards-compatible with pre-split runs where UI smoke & snapshots ran inside `macos`.
            for required_step in LEGACY_COMBINED_MACOS_STEPS:
                if not _step_succeeded(steps, required_step):
                    return False, f"run {run_id} macos missing successful step {required_step!r}"
        else:
            return False, f"run {run_id} expected at most 1 macos-snapshots job, found {len(snapshot_jobs)}"
    else:
        if not _step_succeeded(steps, RUNTIME_HOST_STEP_NAME):
            return False, f"run {run_id} macos missing successful step {RUNTIME_HOST_STEP_NAME!r}"
    if require_attestation_step and not _step_succeeded(steps, ATTESTATION_STEP_NAME):
        return False, f"run {run_id} macos missing successful step {ATTESTATION_STEP_NAME!r}"
    if require_xcframework and not _step_succeeded(steps, XCFRAMEWORK_STEP_NAME):
        return False, f"run {run_id} macos skipped required xcframework step"

    return True, f"verified via run {run_id}"


def _verify_attestation_zip(
    raw_zip: bytes,
    *,
    expected_tree_hash: str,
    expected_run_id: int | str,
    require_xcframework: bool,
    require_ui_app: bool = True,
) -> tuple[bool, str]:
    try:
        with zipfile.ZipFile(io.BytesIO(raw_zip)) as zf:
            if ATTESTATION_FILENAME not in zf.namelist():
                return False, "attestation.json missing from artifact archive"
            info = zf.getinfo(ATTESTATION_FILENAME)
            if info.file_size > MAX_ATTESTATION_BYTES:
                return False, "attestation.json exceeds size cap"
            with zf.open(ATTESTATION_FILENAME) as fp:
                raw_member = fp.read(MAX_ATTESTATION_BYTES + 1)
            if len(raw_member) > MAX_ATTESTATION_BYTES:
                return False, "attestation.json decompressed bytes exceed size cap"
            payload = json.loads(raw_member.decode("utf-8"))
    except (zipfile.BadZipFile, KeyError, UnicodeDecodeError, json.JSONDecodeError) as exc:
        return False, f"invalid attestation archive: {exc}"

    if not isinstance(payload, dict):
        return False, "attestation payload is not a JSON object"
    if payload.get("schema") != ATTESTATION_SCHEMA:
        return False, f"unexpected attestation schema: {payload.get('schema')!r}"
    if payload.get("tree_hash") != expected_tree_hash:
        return False, "attestation tree_hash mismatch"
    if str(payload.get("run_id")) != str(expected_run_id):
        return False, f"attestation run_id {payload.get('run_id')!r} != {expected_run_id!r}"
    ui_app_val = payload.get("ui_app", True)
    if not isinstance(ui_app_val, bool):
        return False, f"invalid attestation ui_app value: {ui_app_val!r}"
    if require_ui_app and ui_app_val is not True:
        return False, "attestation ui_app=false when ui_app is required"
    if require_xcframework and payload.get("xcframework") is not True:
        return False, "attestation xcframework=false when xcframework is required"
    return True, "attestation payload verified"


def check_reuse(
    *,
    repo_slug: str,
    tree_hash: str,
    token: str,
    repo_dir: Path,
    current_run_id: str = "",
    require_xcframework: bool = False,
    require_ui_app: bool = True,
    api_base: str = "https://api.github.com",
) -> tuple[bool, str]:
    """Check whether `tree_hash` was already verified by a successful Softmax Mac run."""
    if not HEX64_RE.fullmatch(tree_hash):
        return False, f"invalid tree hash: {tree_hash!r}"
    if not repo_slug or "/" not in repo_slug:
        return False, f"invalid repo slug: {repo_slug!r}"
    if not token:
        return False, "GITHUB_TOKEN is empty"

    client = GitHubActionsClient(api_base=api_base, token=token)
    artifact_name = artifact_name_for_hash(tree_hash)

    try:
        # Strategy 1: Exact checked-out tree attestation artifact (covers pull_request
        # merge commits, push, merge_group, and workflow_dispatch).
        encoded_name = urllib.parse.quote(artifact_name, safe="")
        art_resp = client.get_json(
            f"/repos/{repo_slug}/actions/artifacts?name={encoded_name}&per_page=20"
        )
        artifacts = art_resp.get("artifacts")
        if isinstance(artifacts, list):
            for artifact in artifacts:
                if not isinstance(artifact, dict):
                    continue
                if artifact.get("name") != artifact_name or artifact.get("expired") is not False:
                    continue
                size = artifact.get("size_in_bytes", 0)
                if not isinstance(size, int) or size <= 0 or size > MAX_ATTESTATION_BYTES:
                    continue
                wf = artifact.get("workflow_run") or {}
                run_id = wf.get("id")
                repo_id = wf.get("repository_id")
                head_repo_id = wf.get("head_repository_id")
                if not isinstance(run_id, int) or repo_id is None or repo_id != head_repo_id:
                    continue
                if current_run_id and str(run_id) == str(current_run_id):
                    continue
                download_url = artifact.get("archive_download_url")
                if not isinstance(download_url, str) or not download_url:
                    continue

                ok_run, reason = verify_run_and_macos_job(
                    client,
                    repo_slug=repo_slug,
                    run_id=run_id,
                    current_run_id=current_run_id,
                    require_xcframework=require_xcframework,
                    require_attestation_step=True,
                    require_ui_app=require_ui_app,
                )
                if not ok_run:
                    sys.stderr.write(f"[softmax-mac-reuse] skipping artifact from run {run_id}: {reason}\n")
                    continue

                raw_zip = client.get_zip_bytes(download_url)
                ok_zip, zip_reason = _verify_attestation_zip(
                    raw_zip,
                    expected_tree_hash=tree_hash,
                    expected_run_id=run_id,
                    require_xcframework=require_xcframework,
                    require_ui_app=require_ui_app,
                )
                if not ok_zip:
                    sys.stderr.write(f"[softmax-mac-reuse] rejecting artifact {artifact.get('id')}: {zip_reason}\n")
                    continue

                return True, f"reusing verified Softmax Mac artifact from run {run_id} (tree {tree_hash[:16]})"

        # Strategy 2: Fallback to recent successful non-PR runs whose exact checked-out
        # commit (`head_sha`) is present in local Git history with the same tree digest.
        runs_resp = client.get_json(
            f"/repos/{repo_slug}/actions/workflows/softmax-mac.yml/runs?status=success&per_page=20"
        )
        runs = runs_resp.get("workflow_runs")
        if isinstance(runs, list):
            for run in runs:
                if not isinstance(run, dict):
                    continue
                run_id = run.get("id")
                if not isinstance(run_id, int):
                    continue
                if current_run_id and str(run_id) == str(current_run_id):
                    continue
                # Never trust pull_request head_sha here: pull_request checks out
                # refs/pull/<N>/merge rather than head_sha.
                if run.get("event") not in ("push", "merge_group", "workflow_dispatch"):
                    continue
                if run.get("conclusion") != "success":
                    continue
                if (run.get("head_repository") or {}).get("full_name") != repo_slug:
                    continue
                head_sha = run.get("head_sha", "")
                if not commit_exists(repo_dir, head_sha):
                    continue
                if compute_tree_hash(repo_dir, head_sha) != tree_hash:
                    continue
                ok_run, reason = verify_run_and_macos_job(
                    client,
                    repo_slug=repo_slug,
                    run_id=run_id,
                    current_run_id=current_run_id,
                    require_xcframework=require_xcframework,
                    require_attestation_step=False,
                    require_ui_app=require_ui_app,
                )
                if ok_run:
                    return True, f"reusing verified Softmax Mac commit {head_sha[:12]} from run {run_id}"
                sys.stderr.write(f"[softmax-mac-reuse] skipping commit-matched run {run_id}: {reason}\n")

    except (urllib.error.URLError, TimeoutError, ValueError, RuntimeError, OSError) as exc:
        return False, f"API/git verification error (failing closed): {exc}"

    return False, f"no prior verified Softmax Mac run found for tree {tree_hash[:16]}"


def _parse_bool(raw: str) -> bool:
    lowered = raw.strip().lower()
    if lowered == "true":
        return True
    if lowered == "false":
        return False
    raise argparse.ArgumentTypeError(f"expected 'true' or 'false', got {raw!r}")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)

    p_hash = sub.add_parser("hash", help="Compute deterministic Softmax Mac input tree hash")
    p_hash.add_argument("--repo-dir", type=Path, default=Path.cwd())
    p_hash.add_argument("--rev", default="HEAD")

    p_att = sub.add_parser("write-attestation", help="Write verified tree attestation JSON")
    p_att.add_argument("--output", type=Path, required=True)
    p_att.add_argument("--tree-hash", required=True)
    p_att.add_argument("--sha", required=True)
    p_att.add_argument("--event", required=True)
    p_att.add_argument("--xcframework", type=_parse_bool, required=True)
    p_att.add_argument("--universal", type=_parse_bool, required=True)
    p_att.add_argument("--ui-app", type=_parse_bool, default=True)
    p_att.add_argument("--run-id", required=True)
    p_att.add_argument("--run-attempt", default="1")

    p_reuse = sub.add_parser("check-reuse", help="Print 'true' iff a verified Softmax Mac run matches")
    p_reuse.add_argument("--repo", required=True, help="owner/repo slug")
    p_reuse.add_argument("--tree-hash", required=True)
    p_reuse.add_argument("--repo-dir", type=Path, default=Path.cwd())
    p_reuse.add_argument("--current-run-id", default="")
    p_reuse.add_argument("--require-xcframework", action="store_true")
    p_reuse.add_argument("--require-ui-app", type=_parse_bool, default=True)
    p_reuse.add_argument("--api-base", default=os.environ.get("GITHUB_API_URL", "https://api.github.com"))

    args = parser.parse_args(argv)
    if args.command == "hash":
        print(compute_tree_hash(args.repo_dir, args.rev))
        return 0
    if args.command == "write-attestation":
        write_attestation(
            args.output,
            tree_hash=args.tree_hash,
            checked_out_sha=args.sha,
            event_name=args.event,
            xcframework=args.xcframework,
            universal=args.universal,
            ui_app=args.ui_app,
            run_id=args.run_id,
            run_attempt=args.run_attempt,
        )
        return 0
    if args.command == "check-reuse":
        token = os.environ.get("GITHUB_TOKEN", "")
        ok, message = check_reuse(
            repo_slug=args.repo,
            tree_hash=args.tree_hash,
            token=token,
            repo_dir=args.repo_dir,
            current_run_id=args.current_run_id,
            require_xcframework=args.require_xcframework,
            require_ui_app=args.require_ui_app,
            api_base=args.api_base,
        )
        sys.stderr.write(f"[softmax-mac-reuse] {message}\n")
        print("true" if ok else "false")
        return 0
    return 2


if __name__ == "__main__":
    raise SystemExit(main())

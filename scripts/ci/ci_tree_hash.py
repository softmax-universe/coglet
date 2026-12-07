#!/usr/bin/env python3
"""Deterministic tree digest and fail-closed merge_group reuse check for Rust & Conformance CI.

For `suite` in `("rust", "conformance")`, `compute_suite_tree_hash(repo, suite, rev)`
computes a domain-separated SHA-256 digest over all tracked Git tree entries at
`rev` (`mode`, `type`, `oid`, NUL-delimited path) where `not ci_paths.is_skip_safe(suite, path)`.

When a direct `normal`-mode run of `.github/workflows/<suite>.yml` passes all
mandatory suite jobs/steps, it uploads a tiny attestation artifact
`Verified-ci-<suite>-<tree_hash>` containing `attestation.json`.

When a PR enters `merge_group` (`bundle-mode == 'normal'`), `source` (`rust.yml`)
and `changes` (`conformance.yml`) check whether an earlier completed `success`
run of `.github/workflows/<suite>.yml` in the same repository already verified
that exact input tree digest.

Security & fail-closed guarantees:
- Any Git, network, HTTP, timeout, ZIP, JSON, or schema error logs a diagnostic
  to stderr and outputs `"false"` (forcing a full suite execution).
- Fork PR runs (`head_repository != repository`) are unconditionally rejected.
- `workflow_call` runs (`dependency-mirror.yml`, `stability.yml`) are rejected via
  strict `run.path == ".github/workflows/<suite>.yml"` matching.
- Skipped or previously-reused runs are rejected by verifying every mandatory
  qualification job (`rust`) or execution step (`conformance`) succeeded.
- Commit-SHA fallback (`Strategy 2`) never trusts `pull_request` `head_sha`
  (only `push`, `merge_group`, and `workflow_dispatch` runs whose exact commit
  exists locally with identical suite tree digest).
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
import zipfile

_SCRIPT_DIR = Path(__file__).resolve().parent
if str(_SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(_SCRIPT_DIR))

import ci_paths  # noqa: E402
from softmax_mac_tree_hash import (  # noqa: E402
    ATTESTATION_FILENAME,
    ATTESTATION_SCHEMA,
    HEX64_RE,
    HEX_OID_RE,
    MAX_ATTESTATION_BYTES,
    GitHubActionsClient,
    _parse_bool,
    _step_succeeded,
    commit_exists,
)

SUITES = ("rust", "conformance")

WORKFLOW_PATHS = {
    "rust": ".github/workflows/rust.yml",
    "conformance": ".github/workflows/conformance.yml",
}

ATTESTATION_STEP_NAMES = {
    "rust": "Record verified Rust CI input tree",
    "conformance": "Record verified Conformance CI input tree",
}

REQUIRED_RUST_JOBS = (
    "source",
    "transform-native (ubuntu-24.04, x86_64)",
    "transform-native (ubuntu-24.04-arm, aarch64)",
    "transform-publication",
    "transform-runtime-arm",
    "r3-aggregate",
    "rust-core",
    "rust-runtime",
    "rust-e2e",
    "factory",
    "memory",
    "rust",
)

REQUIRED_CONFORMANCE_JOBS = (
    "swift-codegen",
    "conformance",
)

REQUIRED_CONFORMANCE_STEPS = (
    "Generated types are current",
    "Full frozen ABI and executable archive WAMR qualification",
    "Hub kernel startup controls and exact-inventory gate (zero skips)",
    "Every registered implementation and claimed suite",
)


def _validate_suite(suite: str) -> str:
    if suite not in SUITES:
        raise ValueError(f"unsupported CI tree-hash suite: {suite!r}")
    return suite


def domain_separator_for_suite(suite: str) -> bytes:
    _validate_suite(suite)
    return f"coglet-ci-{suite}-tree-v1\0".encode("ascii")


def artifact_name_for_suite_hash(suite: str, tree_hash: str) -> str:
    _validate_suite(suite)
    if not HEX64_RE.fullmatch(tree_hash):
        raise ValueError(f"invalid tree hash: {tree_hash!r}")
    return f"Verified-ci-{suite}-{tree_hash}"


def is_suite_tree_input(suite: str, path: str) -> bool:
    """Return True iff `path` is not provably skip-safe for `suite`."""
    _validate_suite(suite)
    if not path:
        return False
    return not ci_paths.is_skip_safe(suite, path)


def compute_suite_tree_hash(repo: Path, suite: str, rev: str = "HEAD") -> str:
    """Compute deterministic domain-separated SHA-256 over `suite` inputs at `rev`."""
    _validate_suite(suite)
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
        if is_suite_tree_input(suite, decoded_path):
            matched.append((raw_path, mode, obj_type, oid))

    if not matched:
        raise ValueError(f"no {suite} input files matched in git tree {rev!r}")

    matched.sort(key=lambda item: item[0])
    digest = hashlib.sha256(domain_separator_for_suite(suite))
    for raw_path, mode, obj_type, oid in matched:
        digest.update(f"{mode} {obj_type} {oid}\t".encode("ascii"))
        digest.update(raw_path)
        digest.update(b"\0")
    return digest.hexdigest()


def write_attestation(
    output: Path,
    *,
    suite: str,
    tree_hash: str,
    checked_out_sha: str,
    event_name: str,
    run_id: str,
    run_attempt: str,
) -> dict:
    _validate_suite(suite)
    if not HEX64_RE.fullmatch(tree_hash):
        raise ValueError(f"invalid tree hash: {tree_hash!r}")
    if not HEX_OID_RE.fullmatch(checked_out_sha):
        raise ValueError(f"invalid commit sha: {checked_out_sha!r}")
    if not str(run_id).isdigit():
        raise ValueError(f"invalid run_id: {run_id!r}")
    payload = {
        "schema": ATTESTATION_SCHEMA,
        "suite": suite,
        "tree_hash": tree_hash,
        "checked_out_sha": checked_out_sha,
        "event_name": event_name,
        "run_id": str(run_id),
        "run_attempt": str(run_attempt),
    }
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(json.dumps(payload, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    return payload


def verify_suite_run(
    client: GitHubActionsClient,
    *,
    suite: str,
    repo_slug: str,
    run_id: int | str,
    current_run_id: str,
    require_attestation_step: bool,
) -> tuple[bool, str]:
    _validate_suite(suite)
    if current_run_id and str(run_id) == str(current_run_id):
        return False, f"run {run_id} is current run"

    expected_workflow = WORKFLOW_PATHS[suite]
    run = client.get_json(f"/repos/{repo_slug}/actions/runs/{run_id}")
    if run.get("status") != "completed" or run.get("conclusion") != "success":
        return False, f"run {run_id} status={run.get('status')} conclusion={run.get('conclusion')}"
    if run.get("path") != expected_workflow:
        return False, f"run {run_id} workflow path={run.get('path')!r} != {expected_workflow!r}"
    base_repo = (run.get("repository") or {}).get("full_name")
    head_repo = (run.get("head_repository") or {}).get("full_name")
    if base_repo != repo_slug or head_repo != repo_slug:
        return False, f"run {run_id} repo mismatch base={base_repo!r} head={head_repo!r}"

    jobs_payload = client.get_json(f"/repos/{repo_slug}/actions/runs/{run_id}/jobs?per_page=100")
    jobs = jobs_payload.get("jobs")
    if not isinstance(jobs, list):
        return False, f"run {run_id} missing jobs list"

    jobs_by_name: dict[str, list[dict]] = {}
    for job in jobs:
        if isinstance(job, dict) and isinstance(job.get("name"), str):
            jobs_by_name.setdefault(job["name"], []).append(job)

    required_jobs = REQUIRED_RUST_JOBS if suite == "rust" else REQUIRED_CONFORMANCE_JOBS
    for job_name in required_jobs:
        matched_jobs = jobs_by_name.get(job_name, [])
        if len(matched_jobs) != 1:
            return False, f"run {run_id} expected 1 job {job_name!r}, found {len(matched_jobs)}"
        job = matched_jobs[0]
        if job.get("status") != "completed" or job.get("conclusion") != "success":
            return (
                False,
                f"run {run_id} job {job_name!r} status={job.get('status')} conclusion={job.get('conclusion')}",
            )

    gate_job_name = "rust" if suite == "rust" else "conformance"
    gate_job = jobs_by_name[gate_job_name][0]
    steps = gate_job.get("steps")
    if not isinstance(steps, list):
        return False, f"run {run_id} job {gate_job_name!r} missing steps"

    if suite == "conformance":
        for required_step in REQUIRED_CONFORMANCE_STEPS:
            if not _step_succeeded(steps, required_step):
                return False, f"run {run_id} conformance missing successful step {required_step!r}"

    if require_attestation_step:
        att_step = ATTESTATION_STEP_NAMES[suite]
        if not _step_succeeded(steps, att_step):
            return False, f"run {run_id} {gate_job_name} missing successful step {att_step!r}"

    return True, f"verified {suite} via run {run_id}"


def _verify_attestation_zip(
    raw_zip: bytes,
    *,
    expected_suite: str,
    expected_tree_hash: str,
    expected_run_id: int | str,
) -> tuple[bool, str]:
    _validate_suite(expected_suite)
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
    if payload.get("suite") != expected_suite:
        return False, f"attestation suite {payload.get('suite')!r} != {expected_suite!r}"
    if payload.get("tree_hash") != expected_tree_hash:
        return False, "attestation tree_hash mismatch"
    if str(payload.get("run_id")) != str(expected_run_id):
        return False, f"attestation run_id {payload.get('run_id')!r} != {expected_run_id!r}"
    checked_out_sha = payload.get("checked_out_sha", "")
    if not isinstance(checked_out_sha, str) or not HEX_OID_RE.fullmatch(checked_out_sha):
        return False, f"invalid attestation checked_out_sha: {checked_out_sha!r}"
    return True, "attestation payload verified"


def check_reuse(
    *,
    suite: str,
    repo_slug: str,
    tree_hash: str,
    token: str,
    repo_dir: Path,
    current_run_id: str = "",
    api_base: str = "https://api.github.com",
) -> tuple[bool, str]:
    """Check whether `tree_hash` was already verified by a successful `suite` CI run."""
    try:
        _validate_suite(suite)
    except ValueError as exc:
        return False, str(exc)
    if not HEX64_RE.fullmatch(tree_hash):
        return False, f"invalid tree hash: {tree_hash!r}"
    if not repo_slug or "/" not in repo_slug:
        return False, f"invalid repo slug: {repo_slug!r}"
    if not token:
        return False, "GITHUB_TOKEN is empty"

    client = GitHubActionsClient(api_base=api_base, token=token)
    artifact_name = artifact_name_for_suite_hash(suite, tree_hash)
    workflow_file = f"{suite}.yml"

    try:
        # Strategy 1: Exact checked-out tree attestation artifact (covers pull_request,
        # push, merge_group, and workflow_dispatch).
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

                ok_run, reason = verify_suite_run(
                    client,
                    suite=suite,
                    repo_slug=repo_slug,
                    run_id=run_id,
                    current_run_id=current_run_id,
                    require_attestation_step=True,
                )
                if not ok_run:
                    sys.stderr.write(f"[ci-reuse:{suite}] skipping artifact from run {run_id}: {reason}\n")
                    continue

                raw_zip = client.get_zip_bytes(download_url)
                ok_zip, zip_reason = _verify_attestation_zip(
                    raw_zip,
                    expected_suite=suite,
                    expected_tree_hash=tree_hash,
                    expected_run_id=run_id,
                )
                if not ok_zip:
                    sys.stderr.write(
                        f"[ci-reuse:{suite}] rejecting artifact {artifact.get('id')}: {zip_reason}\n"
                    )
                    continue

                return True, f"reusing verified {suite} artifact from run {run_id} (tree {tree_hash[:16]})"

        # Strategy 2: Fallback to recent successful non-PR runs whose exact checked-out
        # commit (`head_sha`) is present in local Git history with the same suite tree digest.
        runs_resp = client.get_json(
            f"/repos/{repo_slug}/actions/workflows/{workflow_file}/runs?status=success&per_page=20"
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
                if run.get("event") not in ("push", "merge_group", "workflow_dispatch"):
                    continue
                if run.get("conclusion") != "success":
                    continue
                if (run.get("head_repository") or {}).get("full_name") != repo_slug:
                    continue
                head_sha = run.get("head_sha", "")
                if not commit_exists(repo_dir, head_sha):
                    continue
                if compute_suite_tree_hash(repo_dir, suite, head_sha) != tree_hash:
                    continue
                ok_run, reason = verify_suite_run(
                    client,
                    suite=suite,
                    repo_slug=repo_slug,
                    run_id=run_id,
                    current_run_id=current_run_id,
                    require_attestation_step=False,
                )
                if ok_run:
                    return True, f"reusing verified {suite} commit {head_sha[:12]} from run {run_id}"
                sys.stderr.write(f"[ci-reuse:{suite}] skipping commit-matched run {run_id}: {reason}\n")

    except (urllib.error.URLError, TimeoutError, ValueError, RuntimeError, OSError) as exc:
        return False, f"API/git verification error (failing closed): {exc}"

    return False, f"no prior verified {suite} run found for tree {tree_hash[:16]}"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)

    p_hash = sub.add_parser("hash", help="Compute deterministic suite input tree hash")
    p_hash.add_argument("--suite", choices=SUITES, required=True)
    p_hash.add_argument("--repo-dir", type=Path, default=Path.cwd())
    p_hash.add_argument("--rev", default="HEAD")

    p_att = sub.add_parser("write-attestation", help="Write verified suite tree attestation JSON")
    p_att.add_argument("--output", type=Path, required=True)
    p_att.add_argument("--suite", choices=SUITES, required=True)
    p_att.add_argument("--tree-hash", required=True)
    p_att.add_argument("--sha", required=True)
    p_att.add_argument("--event", required=True)
    p_att.add_argument("--run-id", required=True)
    p_att.add_argument("--run-attempt", default="1")

    p_reuse = sub.add_parser("check-reuse", help="Print 'true' iff a verified suite run matches")
    p_reuse.add_argument("--suite", choices=SUITES, required=True)
    p_reuse.add_argument("--repo", required=True, help="owner/repo slug")
    p_reuse.add_argument("--tree-hash", required=True)
    p_reuse.add_argument("--repo-dir", type=Path, default=Path.cwd())
    p_reuse.add_argument("--current-run-id", default="")
    p_reuse.add_argument("--api-base", default=os.environ.get("GITHUB_API_URL", "https://api.github.com"))

    args = parser.parse_args(argv)
    if args.command == "hash":
        print(compute_suite_tree_hash(args.repo_dir, args.suite, args.rev))
        return 0
    if args.command == "write-attestation":
        write_attestation(
            args.output,
            suite=args.suite,
            tree_hash=args.tree_hash,
            checked_out_sha=args.sha,
            event_name=args.event,
            run_id=args.run_id,
            run_attempt=args.run_attempt,
        )
        return 0
    if args.command == "check-reuse":
        token = os.environ.get("GITHUB_TOKEN", "")
        ok, message = check_reuse(
            suite=args.suite,
            repo_slug=args.repo,
            tree_hash=args.tree_hash,
            token=token,
            repo_dir=args.repo_dir,
            current_run_id=args.current_run_id,
            api_base=args.api_base,
        )
        sys.stderr.write(f"[ci-reuse:{args.suite}] {message}\n")
        print("true" if ok else "false")
        return 0
    return 2


if __name__ == "__main__":
    raise SystemExit(main())

#!/usr/bin/env python3
"""Deterministic tree digest and fail-closed merge_group reuse check for Rust, Conformance & Softmax Mac CI.

For `suite` in `("rust", "conformance", "softmax-mac")`, `compute_suite_tree_hash(repo, suite, rev)`
computes a domain-separated SHA-256 digest over all tracked Git tree entries at
`rev` (`mode`, `type`, `oid`, NUL-delimited path) where `not ci_paths.is_skip_safe(suite, path)`
(`softmax-mac` selects inputs with `ci_inputs.is_mac_tree_input`).

When a direct run of `.github/workflows/<suite>.yml` passes all
mandatory suite jobs/steps, it uploads a tiny attestation artifact
`Verified-ci-<suite>-<tree_hash>` containing `attestation.json`.

When a PR enters `merge_group`, `source` (`rust.yml`),
`changes` (`conformance.yml`) and `changes` (`softmax-mac.yml`) check whether an earlier completed `success`
run of `.github/workflows/<suite>.yml` in the same repository already verified
that exact input tree digest.

Security & fail-closed guarantees:
- Any Git, network, HTTP, timeout, ZIP, JSON, or schema error logs a diagnostic
  to stderr and outputs `"false"` (forcing a full suite execution).
- Fork PR runs (`head_repository != repository`) are unconditionally rejected.
- `workflow_call` runs (`stability.yml`) are rejected via
  strict `run.path == ".github/workflows/<suite>.yml"` matching.
- Skipped or previously-reused runs are rejected by verifying every mandatory
  qualification job (`rust`), execution step (`conformance`) or Mac shard,
  aggregate attestation and selected snapshot step (`softmax-mac`) succeeded.
- Commit-SHA fallback (`Strategy 2`) never trusts `pull_request` `head_sha`
  (only `push`, `schedule`, `merge_group`, and `workflow_dispatch` runs whose exact commit
  exists locally with identical suite tree digest).
"""
from __future__ import annotations

import argparse
import io
import json
import os
from pathlib import Path
import sys
import urllib.error
import urllib.parse
import zipfile

_SCRIPT_DIR = Path(__file__).resolve().parent
if str(_SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(_SCRIPT_DIR))

import ci_paths  # noqa: E402
from ci_inputs import (  # noqa: E402
    ATTESTATION_FILENAME,
    ATTESTATION_SCHEMA,
    HEX64_RE,
    HEX_OID_RE,
    MAX_ATTESTATION_BYTES,
    GitHubActionsClient,
    _parse_bool,
    _step_succeeded,
    commit_exists,
    compute_tree_hash as _compute_tree_hash,
    is_mac_tree_input,
)

SUITES = ("rust", "conformance", "softmax-mac")

WORKFLOW_PATHS = {
    "rust": ".github/workflows/rust.yml",
    "conformance": ".github/workflows/conformance.yml",
    "softmax-mac": ".github/workflows/softmax-mac.yml",
}

ATTESTATION_STEP_NAMES = {
    "rust": "Record verified Rust CI input tree",
    "conformance": "Record verified Conformance CI input tree",
    "softmax-mac": "Record verified Softmax Mac input tree",
}

REQUIRED_RUST_JOBS = (
    "source",
    "transform-native (ubuntu-24.04, x86_64)",
    "transform-native (ubuntu-24.04-arm, aarch64)",
    "transform-native (macos-27, aarch64)",
    "transform-publication",
    "transform-runtime-x86",
    "transform-runtime-arm",
    "r3-aggregate",
    "rust-core",
    "rust-runtime",
    "rust-e2e",
    "rust-visualizer",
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

REQUIRED_MACOS_STEPS = (
    "Build and test app (unit bundles)",
    "Build shipping Release app",
    "Verify bundled helpers and inside-out signing",
)
REQUIRED_SNAPSHOT_STEPS = (
    "Build and test app (UI smoke)",
    "Compare reviewed native snapshots and build HTML side-by-sides",
)
RUNTIME_HOST_STEP_NAME = (
    "RuntimeHostTests + HelperCrashRecoveryTests (cogletd helper socket, speech echo, guest trap, SIGKILL)"
)
ATTESTATION_STEP_NAME = ATTESTATION_STEP_NAMES["softmax-mac"]
XCFRAMEWORK_STEP_NAME = "Rebuild distributable runtime without fault-injection hooks"


REQUIRED_MAC_SHARDS = {
    "macos-swift-packages": (
        "Product app catalog differential and native registry tests",
        "MCPAdapterTests (policy, local stdio, managed sessions)",
        "Hub account tests (before native runtime build)",
        "Test portable core",
    ),
    "macos-runtime-conformance": (
        "Check Darwin proto and prove validator refuses unsupported execution",
        "Darwin ADAPTER SDK randomness",
        "Common app wire scenario against behavioral mock",
        "Settings and sensitive catalog common-wire conformance",
        "HubConnectionTests against real coglet-mock",
        RUNTIME_HOST_STEP_NAME,
    ),
    "macos-app-release": ("Test dev identity pinning and hub helper packaging",),
}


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
    if suite == "softmax-mac":
        return is_mac_tree_input(path)
    return not ci_paths.is_skip_safe(suite, path)


def compute_suite_tree_hash(repo: Path, suite: str, rev: str = "HEAD") -> str:
    """Compute deterministic domain-separated SHA-256 over `suite` inputs at `rev`."""
    _validate_suite(suite)
    return _compute_tree_hash(
        repo, rev, predicate=lambda path: is_suite_tree_input(suite, path),
        domain=domain_separator_for_suite(suite),
    )


def write_attestation(
    output: Path,
    *,
    suite: str,
    tree_hash: str,
    checked_out_sha: str,
    event_name: str,
    run_id: str,
    run_attempt: str,
    ui_app: bool = True,
    xcframework: bool = False,
    universal: bool = False,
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
    if suite == "softmax-mac":
        payload.update(ui_app=bool(ui_app), xcframework=bool(xcframework), universal=bool(universal))
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(json.dumps(payload, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    return payload


def _verify_mac_jobs(
    jobs_by_name: dict[str, list[dict]],
    *,
    run_id: int | str,
    require_xcframework: bool,
    require_attestation_step: bool,
    require_ui_app: bool,
) -> tuple[bool, str]:
    required = {name: list(steps) for name, steps in REQUIRED_MAC_SHARDS.items()}
    if require_ui_app:
        required["macos-app-release"] += list(REQUIRED_MACOS_STEPS)
        required["macos-snapshots"] = list(REQUIRED_SNAPSHOT_STEPS)
        required["macos-ui-tests-2"] = ["Build and test app (UI shard 2)"]
    if require_xcframework:
        required["macos-runtime-conformance"].append(XCFRAMEWORK_STEP_NAME)
    # Both artifact and commit fallback require the aggregate's post-shard proof.
    required["softmax-mac-gate"] = [
        "Require path selection and selected native build", ATTESTATION_STEP_NAME,
    ]
    for name, required_steps in required.items():
        matches = jobs_by_name.get(name, [])
        if len(matches) != 1:
            return False, f"run {run_id} expected 1 {name} job, found {len(matches)}"
        job = matches[0]
        if job.get("status") != "completed" or job.get("conclusion") != "success":
            return False, f"run {run_id} {name} did not succeed"
        steps = job.get("steps")
        if not isinstance(steps, list):
            return False, f"run {run_id} {name} missing steps"
        for step in required_steps:
            if not _step_succeeded(steps, step):
                return False, f"run {run_id} {name} missing successful step {step!r}"
    return True, f"verified softmax-mac via run {run_id}"


def verify_suite_run(
    client: GitHubActionsClient,
    *,
    suite: str,
    repo_slug: str,
    run_id: int | str,
    current_run_id: str,
    require_attestation_step: bool,
    require_xcframework: bool = False,
    require_ui_app: bool = True,
) -> tuple[bool, str]:
    _validate_suite(suite)
    if current_run_id and str(run_id) == str(current_run_id):
        return False, f"run {run_id} is current run"

    expected_workflow = WORKFLOW_PATHS[suite]
    run = client.get_json(f"/repos/{repo_slug}/actions/runs/{run_id}")
    if run.get("status") != "completed" or run.get("conclusion") != "success":
        return False, f"run {run_id} status={run.get('status')} conclusion={run.get('conclusion')}"
    mac_deep = suite == "softmax-mac" and run.get("path") == ".github/workflows/softmax-mac-deep.yml"
    if run.get("path") != expected_workflow and not mac_deep:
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
            name = job["name"]
            if mac_deep and name == "softmax-mac-deep-gate":
                name = "softmax-mac-gate"
            jobs_by_name.setdefault(name, []).append(job)

    if suite == "softmax-mac":
        return _verify_mac_jobs(
            jobs_by_name, run_id=run_id,
            require_xcframework=require_xcframework,
            require_attestation_step=require_attestation_step,
            require_ui_app=require_ui_app,
        )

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
    require_xcframework: bool = False,
    require_ui_app: bool = True,
    expected_sha: str = "",
    require_universal: bool = False,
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
    if expected_sha and checked_out_sha != expected_sha:
        return False, "attestation checked_out_sha mismatch"
    if expected_suite == "softmax-mac":
        ui_app_val = payload.get("ui_app", True)
        if not isinstance(ui_app_val, bool):
            return False, f"invalid attestation ui_app value: {ui_app_val!r}"
        if require_ui_app and ui_app_val is not True:
            return False, "attestation ui_app=false when ui_app is required"
        if require_universal and payload.get("universal") is not True:
            return False, "attestation universal=false when universal is required"
        if require_xcframework and payload.get("xcframework") is not True:
            return False, "attestation xcframework=false when xcframework is required"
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
    require_xcframework: bool = False,
    require_ui_app: bool = True,
    expected_sha: str = "",
    require_universal: bool = False,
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
    mac_opts = {"require_xcframework": require_xcframework, "require_ui_app": require_ui_app}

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
                    **mac_opts,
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
                    expected_sha=expected_sha,
                    require_universal=require_universal,
                    **mac_opts,
                )
                if not ok_zip:
                    sys.stderr.write(
                        f"[ci-reuse:{suite}] rejecting artifact {artifact.get('id')}: {zip_reason}\n"
                    )
                    continue

                return True, f"reusing verified {suite} artifact from run {run_id} (tree {tree_hash[:16]})"

        # Universal qualification needs the explicit attestation field.
        if require_universal:
            return False, "no full universal attestation found"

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
                if run.get("event") not in ("push", "schedule", "merge_group", "workflow_dispatch"):
                    continue
                if run.get("conclusion") != "success":
                    continue
                if (run.get("head_repository") or {}).get("full_name") != repo_slug:
                    continue
                head_sha = run.get("head_sha", "")
                if expected_sha and head_sha != expected_sha:
                    continue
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
                    **mac_opts,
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
    p_att.add_argument("--ui-app", type=_parse_bool, default=True)
    p_att.add_argument("--xcframework", type=_parse_bool, default=False)
    p_att.add_argument("--universal", type=_parse_bool, default=False)

    p_reuse = sub.add_parser("check-reuse", help="Print 'true' iff a verified suite run matches")
    p_reuse.add_argument("--suite", choices=SUITES, required=True)
    p_reuse.add_argument("--repo", required=True, help="owner/repo slug")
    p_reuse.add_argument("--tree-hash", required=True)
    p_reuse.add_argument("--repo-dir", type=Path, default=Path.cwd())
    p_reuse.add_argument("--current-run-id", default="")
    p_reuse.add_argument("--expected-sha", default="")
    p_reuse.add_argument("--require-xcframework", action="store_true")
    p_reuse.add_argument("--require-universal", action="store_true")
    p_reuse.add_argument("--require-ui-app", type=_parse_bool, default=True)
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
            ui_app=args.ui_app,
            xcframework=args.xcframework,
            universal=args.universal,
        )
        return 0
    if args.command == "check-reuse":
        token = os.environ.get("GITHUB_TOKEN", "")
        ok, message = check_reuse(
            expected_sha=args.expected_sha,
            require_universal=args.require_universal,
            suite=args.suite,
            repo_slug=args.repo,
            tree_hash=args.tree_hash,
            token=token,
            repo_dir=args.repo_dir,
            current_run_id=args.current_run_id,
            api_base=args.api_base,
            require_xcframework=args.require_xcframework,
            require_ui_app=args.require_ui_app,
        )
        sys.stderr.write(f"[ci-reuse:{args.suite}] {message}\n")
        print("true" if ok else "false")
        return 0
    return 2


if __name__ == "__main__":
    raise SystemExit(main())

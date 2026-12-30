"""Conservative main-interval selection; partial runs never advance the full baseline."""

import io
import json
import subprocess
import sys
import zipfile
from datetime import UTC, datetime, timedelta
from http.client import HTTPException
from pathlib import Path

from ci_inputs import (
    HEX_OID_RE,
    RUNTIME_ONLY_FILES,
    GitHubActionsClient,
    changed_paths_from_git,
    needs_deep_mac,
    needs_ui_app,
)
from ci_tree_hash import (
    _verify_attestation_zip,
    _verify_mac_jobs,
    compute_suite_tree_hash,
)

WORKFLOW = ".github/workflows/softmax-mac-deep.yml"
# Both qualify main itself. A dispatch always runs every job.
MAIN_EVENTS = ("schedule", "workflow_dispatch")
FAMILIES = ("macos", "ui_app", "universal", "xcframework")
MAX_AGE = timedelta(days=14)


def select_interval(repo: Path, base: str, head: str) -> dict[str, bool]:
    """Only explicitly independent inputs may narrow native coverage."""
    full = dict.fromkeys(FAMILIES, True)
    paths = changed_paths_from_git(repo, base, head, three_dot=False)
    if paths is None:
        return full
    # A deleted/renamed input can change the graph. Never infer independence
    # from its former suffix, even for paths that ordinarily skip native work.
    deleted = subprocess.run(
        [
            "git",
            "-C",
            str(repo),
            "diff",
            "--name-only",
            "--no-renames",
            "--diff-filter=D",
            base,
            head,
        ],
        capture_output=True,
        check=False,
    )
    if deleted.returncode or deleted.stdout:
        return full
    selected = dict.fromkeys(FAMILIES, False)
    for path in paths:
        if not needs_deep_mac([path]):
            continue
        if (
            path.endswith(".swift")
            and not path.endswith("/Package.swift")
            and path.startswith(
                (
                    "apps/softmax-mac/",
                    "surfaces/face-mac/",
                    "sdk/surface-swift/",
                )
            )
        ):
            selected["macos"] = selected["ui_app"] = True
        elif path in RUNTIME_ONLY_FILES and path.endswith(".rs"):
            selected["macos"] = selected["xcframework"] = True
            # These known non-FFI inputs retain helper/socket and packaging
            # tests, but not Xcode UI or universal app-helper packaging. Arbitrary Rust changes still run all.
            selected["ui_app"] |= needs_ui_app([path])
        else:
            return full
    return selected


def verified_baseline(
    client,
    repo: Path,
    slug: str,
    head: str,
    current_run: str,
    now: datetime | None = None,
) -> str:
    """Return a recent full verified main ancestor, or refuse optimization.

    A head that already passed is its own baseline, so nothing runs again.
    Failed or partially executed cancelled runs block older green evidence.
    Cancelled runs with no jobs in any attempt may be traversed: the interval
    from the older baseline still covers their commits. Successful partial/docs
    runs can also be traversed, but never become the baseline. Bound API work.
    """
    now = now or datetime.now(UTC)
    runs = client.get_json(
        f"/repos/{slug}/actions/workflows/softmax-mac-deep.yml/runs"
        "?branch=main&status=completed&per_page=100"
    )["workflow_runs"]
    for run in runs:
        if str(run["id"]) == current_run or run["event"] not in MAIN_EVENTS:
            continue
        if (
            run["status"] != "completed"
            or run["conclusion"] not in ("success", "cancelled")
            or run["path"] != WORKFLOW
            or run["head_branch"] != "main"
            or run["repository"]["full_name"] != slug
            or run["head_repository"]["full_name"] != slug
        ):
            return ""
        age = now - datetime.fromisoformat(run["created_at"])
        if not timedelta(0) <= age <= MAX_AGE:
            return ""
        sha = run["head_sha"]
        if (
            not HEX_OID_RE.fullmatch(sha)
            or subprocess.run(
                ["git", "-C", str(repo), "merge-base", "--is-ancestor", sha, head],
                capture_output=True,
                check=False,
            ).returncode
        ):
            return ""
        run_id = run["id"]
        if run["conclusion"] == "cancelled":
            # The default jobs endpoint hides previous attempts. A cancelled
            # rerun must not conceal native work (or failures) from an earlier one.
            jobs = client.get_json(
                f"/repos/{slug}/actions/runs/{run_id}/jobs?filter=all&per_page=100"
            )
            if jobs["total_count"] == 0 and jobs["jobs"] == []:
                continue
            return ""
        jobs = client.get_json(f"/repos/{slug}/actions/runs/{run_id}/jobs?per_page=100")
        if jobs["total_count"] > 100:
            return ""
        if any(job.get("run_attempt") != run["run_attempt"] for job in jobs["jobs"]):
            return ""
        by_name = {}
        for job in jobs["jobs"]:
            name = job["name"].replace("softmax-mac-deep-gate", "softmax-mac-gate")
            by_name.setdefault(name, []).append(job)
        ok, _ = _verify_mac_jobs(
            by_name,
            run_id=run_id,
            require_xcframework=True,
            require_attestation_step=True,
            require_ui_app=True,
        )
        if not ok:
            # A successful partial/docs selection qualifies this exact head's
            # requested interval, not an ancestor for another commit. Trust the
            # aggregate only with its executed selection check, complete job
            # inventory and current attempt. Never mint native evidence here.
            expected = {"changes", "softmax-mac-gate", "macos-swift-packages",
                        "macos-runtime-conformance", "macos-app-release",
                        "macos-snapshots", "macos-ui-tests-2"}
            if sha == head and set(by_name) == expected and all(
                len(matches) == 1 and matches[0]["status"] == "completed"
                and matches[0]["conclusion"] in ("success", "skipped")
                for matches in by_name.values()
            ):
                gate = by_name["softmax-mac-gate"][0]
                if (by_name["changes"][0]["conclusion"] == "success"
                    and gate["conclusion"] == "success"
                    and any(step["name"] == "Require path selection and selected native build"
                            and step["conclusion"] == "success" for step in gate["steps"])):
                    return head
            continue  # partial successes are not full native ancestor evidence
        tree_hash = compute_suite_tree_hash(repo, "softmax-mac", sha)
        artifacts = client.get_json(
            f"/repos/{slug}/actions/runs/{run_id}/artifacts?per_page=100"
        )
        if artifacts["total_count"] > 100:
            return ""
        for artifact in artifacts["artifacts"]:
            if (
                artifact["name"] != f"Verified-ci-softmax-mac-{tree_hash}"
                or artifact["expired"]
            ):
                continue
            raw = client.get_zip_bytes(artifact["archive_download_url"])
            ok, _ = _verify_attestation_zip(
                raw,
                expected_suite="softmax-mac",
                expected_tree_hash=tree_hash,
                expected_run_id=run_id,
                require_ui_app=True,
                require_xcframework=True,
            )
            if not ok:
                return ""
            with zipfile.ZipFile(io.BytesIO(raw)) as archive:
                payload = json.loads(archive.read("attestation.json"))
            if (
                payload.get("universal") is True
                and payload["checked_out_sha"] == sha
                and payload["event_name"] == run["event"]
                and str(payload["run_attempt"]) == str(run["run_attempt"])
            ):
                return sha
        return ""  # full jobs without matching evidence cannot seed an interval
    return ""


def main_selection(repo: Path, env: dict) -> dict[str, bool]:
    try:
        client = GitHubActionsClient(
            "https://api.github.com", env["GITHUB_TOKEN"], timeout=5
        )
        base = verified_baseline(
            client, repo, env["REPO_SLUG"], env["GITHUB_SHA"], env["CURRENT_RUN_ID"]
        )
        if base:
            return select_interval(repo, base, env["GITHUB_SHA"])
    except (
        KeyError,
        TypeError,
        ValueError,
        OSError,
        AttributeError,
        zipfile.BadZipFile,
        HTTPException,
        subprocess.SubprocessError,
    ) as exc:
        print(f"Cannot verify main baseline: {type(exc).__name__}", file=sys.stderr)
    return dict.fromkeys(FAMILIES, True)

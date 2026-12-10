#!/usr/bin/env python3
"""Fail-closed CI path classifier for required Coglet workflows.

On push, workflow_call, workflow_dispatch, empty/missing SHAs, or any unknown
path, every suite fails closed and returns "true" (must run).

On pull_request and merge_group, a suite returns "false" ONLY when EVERY
changed file is strictly inside that suite's provably-unrelated skip set.
"""
import os
from pathlib import Path
import subprocess
import sys

ROOT_DOCS = frozenset({
    "README.md",
    "AGENTS.md",
    "FOUNDATION-STATE.md",
    "M1b2-acceptance.md",
    ".gitignore",
    ".gitattributes",
})

# Suites that can safely skip a changed path. Anything not explicitly matched
# fails closed (runs the suite).
DOCS_PREFIXES = ("docs/", ".repopt/")


def is_doc_only(path: str) -> bool:
    if path in ROOT_DOCS or path.startswith(DOCS_PREFIXES):
        return True
    # Standalone markdown files outside spec/ and conformance/ (which contain
    # fixtures/READMEs checked by spec/conformance tooling).
    if path.endswith(".md") and not path.startswith(("spec/", "conformance/")):
        return True
    return False


def is_skip_safe(suite: str, path: str) -> bool:
    """Return True iff `path` provably cannot affect `suite`."""
    if not path:
        return False
    # Any workflow or CI script change must fail closed for the affected suite.
    if path.startswith((".github/", "scripts/ci/", "ci/")):
        softmax_mac_ci_files = (
            ".github/workflows/softmax-mac.yml",
            ".github/workflows/softmax-mac-release.yml",
            "scripts/ci/softmax_mac_paths.py",
            "scripts/ci/test_softmax_mac_paths.py",
            "scripts/ci/softmax_mac_tree_hash.py",
            "scripts/ci/test_softmax_mac_tree_hash.py",
        )
        if path in softmax_mac_ci_files:
            return True
        if suite == "go" and path in (
            ".github/workflows/docs.yml",
            ".github/workflows/python.yml",
            ".github/workflows/rust.yml",
            ".github/workflows/apple-check.yml",
            ".github/workflows/ios-runtime-release.yml",
            ".github/workflows/macos-runtime-release.yml",
            ".github/workflows/swift.yml",
            ".github/workflows/surface-readiness.yml",
            ".github/workflows/wamr-platforms.yml",
        ):
            return True
        if suite == "python" and path in (
            ".github/workflows/docs.yml",
            ".github/workflows/go.yml",
            ".github/workflows/apple-check.yml",
            ".github/workflows/ios-runtime-release.yml",
            ".github/workflows/macos-runtime-release.yml",
            ".github/workflows/swift.yml",
            ".github/workflows/wamr-platforms.yml",
        ):
            return True
        if suite == "swift-codegen" and path in (
            ".github/workflows/docs.yml",
            ".github/workflows/go.yml",
            ".github/workflows/python.yml",
            ".github/workflows/rust.yml",
            ".github/workflows/apple-check.yml",
            ".github/workflows/ios-runtime-release.yml",
            ".github/workflows/macos-runtime-release.yml",
            ".github/workflows/wamr-platforms.yml",
        ):
            return True
        if suite == "apple-check" and path in (
            ".github/workflows/docs.yml",
            ".github/workflows/go.yml",
            ".github/workflows/python.yml",
            ".github/workflows/swift.yml",
            ".github/workflows/surface-readiness.yml",
        ):
            return True
        if suite == "rust" and path in (
            ".github/workflows/docs.yml",
            ".github/workflows/go.yml",
            ".github/workflows/swift.yml",
            ".github/workflows/surface-readiness.yml",
            ".github/workflows/wamr-platforms.yml",
        ):
            return True
        if suite == "conformance" and path in (
            ".github/workflows/docs.yml",
            ".github/workflows/ios-runtime-release.yml",
            ".github/workflows/macos-runtime-release.yml",
            ".github/workflows/wamr-platforms.yml",
        ):
            return True
        return False

    # Recursive dependency hygiene includes Cargo projects outside the root
    # workspace, even below otherwise unrelated product/SDK directories.
    if suite == "rust" and Path(path).name in ("Cargo.toml", "Cargo.lock"):
        return False

    if suite == "rust" and Path(path).suffix == ".rs":
        return False

    if is_doc_only(path):
        return True

    if suite == "rust":
        # Standalone non-Rust product/SDK trees outside the Cargo workspace.
        return path.startswith((
            "apps/softmax-mac/",
            "surfaces/",
            "sdk/surface-go/",
            "sdk/surface-swift/",
            "deploy/",
            "skills/",
        ))

    if suite == "apple-check":
        # Type-checks the Rust workspace for aarch64-apple-darwin only.
        return path.startswith((
            "apps/",
            "surfaces/",
            "sdk/surface-go/",
            "sdk/surface-python/",
            "sdk/surface-swift/",
            "sim/",
            "tools/",
            "deploy/",
            "release/",
            "spikes/",
            "skills/",
        ))

    if suite == "go":
        # Runs sdk/surface-go, surface-0.2 Python/Go conformance, and codegen/test_go.py.
        return path.startswith((
            "apps/",
            "surfaces/",
            "crates/",
            "coglets/",
            "sdk/guest-rust/",
            "sdk/fast-loop/",
            "sdk/memory/",
            "sdk/surface-rust/",
            "sdk/surface-swift/",
            "sim/",
            "tools/",
            "tests/",
            "deploy/",
            "release/",
            "spikes/",
            "skills/",
        ))

    if suite == "python":
        # Runs sdk/surface-python, sim, and tools/visualizer (which builds cogletd).
        return path.startswith((
            "apps/softmax-mac/",
            "surfaces/",
            "sdk/surface-go/",
            "sdk/surface-swift/",
            "deploy/",
            "spikes/",
            "skills/",
        ))

    if suite == "swift-codegen":
        # Runs codegen/test_swift.py and `swift test --package-path sdk/surface-swift`.
        return path.startswith((
            "apps/",
            "surfaces/",
            "crates/",
            "coglets/",
            "sdk/guest-rust/",
            "sdk/fast-loop/",
            "sdk/memory/",
            "sdk/surface-rust/",
            "sdk/surface-go/",
            "sdk/surface-python/",
            "sim/",
            "tools/",
            "tests/",
            "deploy/",
            "release/",
            "spikes/",
            "skills/",
        ))

    if suite == "conformance":
        # Conformance touches spec/, codegen/, conformance/, Rust/Go/Python SDKs,
        # crates/, and apps/softmax-mac/Surface/ fixtures. Skip only pure docs,
        # standalone surface apps, release scripts, deploy manifests, and JS skills.
        return path.startswith((
            "surfaces/",
            "deploy/",
            "release/",
            "spikes/",
            "skills/",
        ))

    raise ValueError(f"Unknown CI suite: {suite}")


SUITES = ("rust", "apple-check", "go", "python", "swift-codegen", "conformance")


def needs_suite(suite: str, paths: list[str]) -> bool:
    if suite not in SUITES:
        raise ValueError(f"Unknown CI suite: {suite}")
    cleaned = [p for p in paths if p]
    if not cleaned:
        # Empty diff list fails closed: never skip when we cannot prove scope.
        return True
    return any(not is_skip_safe(suite, p) for p in cleaned)


def changed_paths_from_git(repo: Path, base_sha: str, head_sha: str) -> list[str] | None:
    if not base_sha or not head_sha:
        return None
    result = subprocess.run(
        ["git", "-C", str(repo), "diff", "--name-only", "--no-renames", "-z", f"{base_sha}...{head_sha}"],
        capture_output=True,
    )
    if result.returncode != 0:
        return None
    raw = result.stdout.decode("utf-8", errors="surrogateescape")
    return [p for p in raw.split("\0") if p]


def should_run(
    suite: str,
    event: str,
    repo: Path,
    base_sha: str = "",
    head_sha: str = "",
    bundle_mode: str = "",
) -> bool:
    if suite not in SUITES:
        raise ValueError(f"Unknown CI suite: {suite}")
    if bundle_mode and bundle_mode != "normal":
        return True
    if event not in ("pull_request", "merge_group"):
        return True
    paths = changed_paths_from_git(repo, base_sha, head_sha)
    if paths is None:
        return True
    return needs_suite(suite, paths)


def main(argv: list[str]) -> int:
    if len(argv) != 2 or argv[1] not in SUITES:
        sys.stderr.write(f"Usage: {argv[0]} <{'|'.join(SUITES)}>\n")
        return 2
    suite = argv[1]
    event = os.environ.get("EVENT_NAME", "")
    base_sha = os.environ.get("BASE_SHA", "")
    head_sha = os.environ.get("HEAD_SHA", "")
    bundle_mode = os.environ.get("BUNDLE_MODE", "")
    run = should_run(suite, event, Path.cwd(), base_sha, head_sha, bundle_mode)
    print("true" if run else "false")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))

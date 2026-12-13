#!/usr/bin/env python3
"""Select one immutable source for required Rust/native integration checks.

Legacy PRs get merge-result coverage, NOT publication qualification of their head.
Never infer compatibility from missing files: modern source deletion must fail in
its own exact checkout, not opt into another tree. See docs/ci-rust-source.md.
"""
import os
from pathlib import Path
import re
import subprocess

# First reviewed exact-head qualification contract (PR159). This is an ancestry
# boundary, not a moving branch name or an existence probe of PR-controlled files.
CONTRACT = "87341a29b3716d3e147df041cfdf4df0507a74d8"
# PR171 first requires the production selected-profile peer in this workflow.
# Later workflow generations must not demand these inputs from older exact heads.
PROFILE_BOUNDARY = "ebad856289393a2a770478a038fe12296bc29385"
PROFILE_INPUTS = (
    "crates/coglet-runtime/tools/profile_fixture_bridge.py",
    "crates/coglet-runtime/tools/test_profile_fixture_bridge.py",
    "conformance/impls-surface02-runtime.toml",
    "conformance/tests/test_expect_close.py",
)
# PR206 first requires the R3 publication/runtime closure in this workflow. Older
# exact heads, even with coincidentally present files, never qualify for it.
R3_BOUNDARY = "e88fc139b3fd2b43b84136f2e7a33fb8c0f33a54"
R3_INPUTS = (
    "crates/coglet-hub/check_r3.py",
    "crates/coglet-hub/test_check_r3.py",
    "crates/coglet-hub/Cargo.toml",
    "crates/coglet-hub/tests/build/qualified-ci.json",
    "crates/coglet-hub/tests/build/r3.rs",
    "crates/coglet-hub/tests/build/r3_live.rs",
    "crates/coglet-hub/tests/build/r3_guest.rs",
    "crates/coglet-hub/tests/build/r3_runtime.rs",
)

# PR315 introduces the standalone compiled-memory checker. This immutable source
# boundary also classifies PR heads selected by a later workflow merge.
MEMORY_BOUNDARY = "067fa13044e9e9f5bf49b9df1b888dd5886daa90"
MEMORY_INPUTS = (
    "coglets/memory/check.py",
    "coglets/memory/test_check.py",
    "coglets/memory/Cargo.toml",
    "coglets/memory/Cargo.lock",
    "coglets/memory/host/Cargo.toml",
    "coglets/memory/host/Cargo.lock",
    "coglets/memory/host/tests/native.rs",
    "coglets/memory/host/tests/native_review.rs",
    "coglets/memory/runner/Cargo.toml",
    "coglets/memory/runner/Cargo.lock",
    "coglets/memory/runner/tests/compiled.rs",
    "coglets/memory/runner/tests/brain_sync.rs",
)


# Hosted recovery service tests and locked dependency closure first gated here.
# This is newer than coglets/memory; old memory sources must still run its checks.
HOSTED_MEMORY_BOUNDARY = "ce75a28c617ab60a13bea2b49e421681633aa768"
HOSTED_MEMORY_INPUTS = (
    "hosted-memory/Cargo.toml",
    "hosted-memory/Cargo.lock",
    "hosted-memory/src/main.rs",
    "hosted-memory/src/service_state.rs",
)


# PR305 incremental default-off privacy foundation, not H-private qualification.
# The boundary retains the checker, named receiver regressions and feature source.
PRIVATE_FOUNDATION_BOUNDARY = "42047d2c587c538f30cb07725d2f9a218945de93"
PRIVATE_FOUNDATION_INPUTS = (
    "scripts/ci/check_private_foundation.py",
    "scripts/ci/test_private_foundation.py",
    "crates/coglet-runtime/Cargo.toml",
    "crates/coglet-hub/Cargo.toml",
    "crates/coglet-runtime/src/execution/private_read.rs",
    "crates/coglet-runtime/src/device/private_publication.rs",
    "crates/coglet-runtime/src/private_read_component_tests.rs",
    "crates/coglet-runtime/src/device/private_publication_tests.rs",
)


# PR444's final native proof commit introduces all four zero-skip restore tests.
# Classify selected-source ancestry, not files found in the workflow merge tree.
RETAINED_RESTORE_BOUNDARY = "87503f19e8b7815763e1dfe226b56867261c24fc"
RETAINED_RESTORE_INPUTS = (
    "crates/coglet-hub/tests/operator_saga.rs",
    "crates/coglet-hub/tests/promotion/managed_restart.rs",
    "crates/coglet-hub/tests/promotion/retained_restore_native.rs",
    "crates/coglet-hub/tests/promotion/retained_restore_crash.rs",
    "crates/coglet-hub/tests/promotion/retained_restore_signer.rs",
)


def git(repo, *args):
    return subprocess.run(["git", "-C", str(repo), *args], check=True, text=True, capture_output=True).stdout.strip()


def commit(repo, sha):
    if not re.fullmatch(r"[0-9a-f]{40}", sha):
        raise ValueError("source identity must be a full immutable commit SHA")
    if git(repo, "rev-parse", "--verify", sha + "^{commit}") != sha:
        raise ValueError("source identity did not resolve to the requested commit")
    return sha


def ancestor(repo, older, newer):
    result = subprocess.run(["git", "-C", str(repo), "merge-base", "--is-ancestor", older, newer])
    if result.returncode not in (0, 1):
        result.check_returncode()
    return result.returncode == 0


def select_source(repo, event, run_sha, head_sha="", *, contract=CONTRACT):
    commit(repo, contract)
    commit(repo, run_sha)
    selected, scope = run_sha, "exact-head"
    if event == "pull_request":
        commit(repo, head_sha)
        parents = git(repo, "show", "-s", "--format=%P", run_sha).split()
        if len(parents) != 2 or parents[1] != head_sha:
            raise ValueError("event merge must have the exact event PR head as second parent")
        if ancestor(repo, contract, head_sha):
            selected = head_sha
        else:
            scope = "merge-integration-only"
    if not ancestor(repo, contract, selected):
        raise ValueError("selected source predates the native qualification contract")
    return selected, scope


def generation_required(repo, selected, boundary, inputs, what):
    """Classify the actual selected source, never the mutable base or file absence."""
    commit(repo, boundary)
    commit(repo, selected)
    # A locally present boundary object does not make truncated ancestry complete.
    if git(repo, "rev-parse", "--is-shallow-repository") != "false":
        raise ValueError(f"{what} generation requires complete source ancestry")
    if not ancestor(repo, boundary, selected):
        return False
    for path in inputs:
        entry = git(repo, "ls-tree", selected, "--", path).split()
        if len(entry) != 4 or entry[0] not in ("100644", "100755") or entry[1] != "blob" or entry[3] != path:
            raise ValueError(f"required selected-{what} input is not a regular blob: {path}")
    return True


def profile_required(repo, selected, *, boundary=PROFILE_BOUNDARY):
    return generation_required(repo, selected, boundary, PROFILE_INPUTS, "profile")


def r3_required(repo, selected, *, boundary=R3_BOUNDARY):
    return generation_required(repo, selected, boundary, R3_INPUTS, "r3")


def memory_required(repo, selected, *, boundary=MEMORY_BOUNDARY):
    return generation_required(repo, selected, boundary, MEMORY_INPUTS, "memory")


def hosted_memory_required(repo, selected, *, boundary=HOSTED_MEMORY_BOUNDARY):
    return generation_required(repo, selected, boundary, HOSTED_MEMORY_INPUTS, "hosted-memory")


def private_foundation_required(repo, selected, *, boundary=PRIVATE_FOUNDATION_BOUNDARY):
    return generation_required(repo, selected, boundary, PRIVATE_FOUNDATION_INPUTS, "private-foundation")


def retained_restore_required(repo, selected, *, boundary=RETAINED_RESTORE_BOUNDARY):
    return generation_required(repo, selected, boundary, RETAINED_RESTORE_INPUTS, "retained-restore")


if __name__ == "__main__":
    import importlib.util

    sha, scope = select_source(Path.cwd(), os.environ["SOURCE_EVENT"], os.environ["SOURCE_RUN_SHA"], os.environ.get("SOURCE_PR_HEAD", ""))
    required = profile_required(Path.cwd(), sha)
    r3 = r3_required(Path.cwd(), sha)
    memory = memory_required(Path.cwd(), sha)
    hosted_memory = hosted_memory_required(Path.cwd(), sha)
    private = private_foundation_required(Path.cwd(), sha)
    restore = retained_restore_required(Path.cwd(), sha)
    paths_spec = importlib.util.spec_from_file_location("ci_paths", Path(__file__).with_name("ci_paths.py"))
    assert paths_spec is not None and paths_spec.loader is not None
    ci_paths = importlib.util.module_from_spec(paths_spec)
    paths_spec.loader.exec_module(ci_paths)
    run_rust = ci_paths.should_run(
        "rust",
        os.environ["SOURCE_EVENT"],
        Path.cwd(),
        os.environ.get("SOURCE_BASE_SHA", ""),
        os.environ.get("SOURCE_HEAD_SHA", ""),
        os.environ.get("SOURCE_BUNDLE_MODE", ""),
    )
    if os.environ.get("SOURCE_EVENT") == "pull_request" and os.environ.get("SOURCE_PR_DRAFT") == "true":
        run_rust = False
    r3_status = "required" if r3 else f"NOT EXECUTED/QUALIFIED (selected source predates {R3_BOUNDARY})"
    profile_status = "required" if required else f"not applicable (selected source predates {PROFILE_BOUNDARY}); not executed or qualified"
    print(f"Required Rust source: {sha} ({scope})")
    print(f"Rust legs required by changed paths: {run_rust}")
    print(f"Selected-profile qualification: {profile_status}")
    print(f"R3 publication/runtime qualification: {r3_status}")
    memory_status = "required" if memory else f"NOT EXECUTED/QUALIFIED (selected source predates {MEMORY_BOUNDARY})"
    print(f"Standalone memory qualification: {memory_status}")
    hosted_memory_status = "required" if hosted_memory else f"NOT EXECUTED/QUALIFIED (selected source predates {HOSTED_MEMORY_BOUNDARY})"
    print(f"Hosted memory qualification: {hosted_memory_status}")
    private_status = "required (foundation only; H-private withheld)" if private else f"NOT EXECUTED/QUALIFIED (selected source predates {PRIVATE_FOUNDATION_BOUNDARY})"
    print(f"Private foundation: {private_status}")
    restore_status = "required" if restore else f"NOT EXECUTED/QUALIFIED (selected source predates {RETAINED_RESTORE_BOUNDARY})"
    print(f"Native M3 retained-LKG restore: {restore_status}")
    with open(os.environ["GITHUB_OUTPUT"], "a") as output:
        output.write(f"hosted-memory-required={str(hosted_memory).lower()}\nhosted-memory-boundary={HOSTED_MEMORY_BOUNDARY}\n")
        output.write(f"retained-restore-required={str(restore).lower()}\nretained-restore-boundary={RETAINED_RESTORE_BOUNDARY}\n")
        output.write(f"private-foundation-required={str(private).lower()}\nprivate-foundation-boundary={PRIVATE_FOUNDATION_BOUNDARY}\n")
        output.write(f"memory-required={str(memory).lower()}\nmemory-boundary={MEMORY_BOUNDARY}\n")
        output.write(f"sha={sha}\nscope={scope}\nrun-rust={str(run_rust).lower()}\nprofile-required={str(required).lower()}\nprofile-boundary={PROFILE_BOUNDARY}\nr3-required={str(r3).lower()}\nr3-boundary={R3_BOUNDARY}\n")
    with open(os.environ["GITHUB_STEP_SUMMARY"], "a") as summary:
        summary.write(f"## Hosted memory\n\n- Actual selected checkout: `{sha}`\n- Generation boundary: `{HOSTED_MEMORY_BOUNDARY}`\n- Qualification: **{hosted_memory_status}**\n\n")
        summary.write(f"## Native M3 retained-LKG restore\n\n- Actual selected checkout: `{sha}`\n- Generation boundary: `{RETAINED_RESTORE_BOUNDARY}`\n- Qualification: **{restore_status}**\n\n")
        summary.write(f"## Private foundation\n\n- Actual selected checkout: `{sha}`\n- Generation boundary: `{PRIVATE_FOUNDATION_BOUNDARY}`\n- Scope: **{private_status}**\n\n")
        summary.write(f"## Standalone memory\n\n- Actual selected checkout: `{sha}`\n- Generation boundary: `{MEMORY_BOUNDARY}`\n- Qualification: **{memory_status}**\n\n")
        summary.write(f"## Required Rust source\n\n- Event SHA: `{os.environ['SOURCE_RUN_SHA']}`\n- PR head: `{os.environ.get('SOURCE_PR_HEAD', '')}`\n- Actual selected checkout: `{sha}`\n- Scope: **{scope}**\n- Rust legs required by changed paths: **{str(run_rust).lower()}**\n- Selected-profile generation boundary: `{PROFILE_BOUNDARY}`\n- Selected-profile qualification: **{profile_status}**\n- R3 generation boundary: `{R3_BOUNDARY}`\n- R3 publication/runtime qualification: **{r3_status}**\n\nBoth native architectures and the Rust aggregate use this SHA. Merge-integration-only artifacts do **not** qualify the PR head for transform publication. Manifest checkout identities and the publication verifier remain authoritative.\n")

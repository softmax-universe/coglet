#!/usr/bin/env python3
"""Shared CI input policies, Git tree hashing and Actions transport.

Suite adapters keep their distinct qualification/attestation contracts. All path
selection and deterministic digest mechanics live here so changes invalidate the
same inputs used for execution. Unknown core paths and missing diffs fail closed.
"""
from __future__ import annotations
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import urllib.parse
import urllib.request

ATTESTATION_FILENAME = "attestation.json"
ATTESTATION_SCHEMA = 1
MAX_ATTESTATION_BYTES = 65536
HEX64_RE = re.compile(r"^[0-9a-f]{64}$")
HEX_OID_RE = re.compile(r"^[0-9a-f]{40}([0-9a-f]{24})?$")


PREFIXES = (
    "apps/softmax-mac/",
    "surfaces/face-mac/",
    "surfaces/observability-ui/",
    "sdk/surface-swift/",
    "sdk/surface-python/",  # executable behavioral mock in the common app wire proof
    "crates/coglet-runtime/include/",
    # The app now packages the finite installed browser host from coglet-hub.
    "crates/coglet-hub/",
    "crates/coglet-runtime/src/browser_",
    "coglets/speech-echo/",
    "spec/catalogs/",  # five are bundled in the app
)
FILES = {
    "crates/coglet-mock/examples/app_surface_peer.rs",
    "crates/coglet-mock/tests/support/app_surface_peer.rs",
    "crates/coglet-runtime/examples/qualify_apple_guest.rs",
    "crates/coglet-runtime/src/ffi.rs",
    "crates/coglet-runtime/src/surface.rs",
    "crates/coglet-runtime/src/lib.rs",
    "crates/coglet-runtime/Cargo.toml",
    "crates/coglet-runtime/cbindgen.toml",
    "crates/coglet-engine/src/nancanon.rs",
    "docs/adr/0003-determinism-rules.md",
    "spec/tests/reference_cddl.py",
    "spec/tests/reference_cddl.rb",
    "scripts/build-runtime-xcframework.sh",
    "scripts/ci/ci_inputs.py",
    "scripts/ci/test_ci_inputs.py",
    "scripts/ci/softmax_mac_paths.py",
    "scripts/ci/softmax_mac_main.py",
    "scripts/ci/test_softmax_mac_main.py",
    "scripts/ci/test_softmax_mac_paths.py",
    "scripts/ci/ci_tree_hash.py",
    "scripts/ci/test_ci_tree_hash.py",
    "scripts/ci/test_ci_tree_hash_mac.py",
    ".github/workflows/softmax-mac.yml",
    ".github/actions/softmax-ui-setup/action.yml",
    "scripts/ci/test_softmax_ui_shards.py",
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain.toml",
    ".cargo/config.toml",
}

# Non-FFI Rust runtime and Cargo workspace inputs that exercise the helper/runtime
# socket tests (`RuntimeHostTests + HelperCrashRecoveryTests`) without affecting
# the Xcode app bundle, Swift UI, wire conformance scripts, or C FFI headers.
RUNTIME_ONLY_FILES = frozenset({
    "crates/coglet-runtime/examples/qualify_apple_guest.rs",
    "crates/coglet-runtime/src/surface.rs",
    "crates/coglet-runtime/src/lib.rs",
    "crates/coglet-runtime/Cargo.toml",
    "crates/coglet-engine/src/nancanon.rs",
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain.toml",
    ".cargo/config.toml",
})

UI_APP_PREFIXES = PREFIXES
UI_APP_FILES = frozenset(FILES - RUNTIME_ONLY_FILES)


XCFRAMEWORK_PREFIXES = (
    "crates/coglet-runtime/include/",
)
XCFRAMEWORK_FILES = {
    "crates/coglet-runtime/src/ffi.rs",
    "crates/coglet-runtime/src/lib.rs",
    "crates/coglet-runtime/Cargo.toml",
    "crates/coglet-runtime/cbindgen.toml",
    "scripts/build-runtime-xcframework.sh",
}


def is_hub_non_build_path(path):
    """Hub integration tests/docs/check scripts are not inputs to bundled helpers."""
    prefix = "crates/coglet-hub/"
    if not path.startswith(prefix):
        return False
    relative = path[len(prefix):]
    return (
        relative.startswith("tests/")
        or relative.endswith(".md")
        or ("/" not in relative and "check_r3" in relative and relative.endswith(".py"))
    )


def is_mac_path(path):
    return bool(path) and not is_hub_non_build_path(path) and (
        path in FILES or path.startswith(PREFIXES)
    )


def is_ui_app_path(path):
    # Both the work-hub and browser host are bundled: retain production hub UI
    # coverage, even for non-browser internals; only non-build inputs can skip.
    return bool(path) and not is_hub_non_build_path(path) and (
        path in UI_APP_FILES or path.startswith(UI_APP_PREFIXES)
    )


def is_xcframework_path(path):
    return bool(path) and (
        path in XCFRAMEWORK_FILES or path.startswith(XCFRAMEWORK_PREFIXES)
    )


def needs_mac(paths):
    return any(is_mac_path(path) for path in paths)


def needs_ui_app(paths):
    return any(is_ui_app_path(path) for path in paths)


def needs_xcframework(paths):
    return any(is_xcframework_path(path) for path in paths)



ROOT_DOCS = frozenset({
    "README.md",
    "AGENTS.md",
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
    if suite == "flightdeck":
        # Browser tests load only this package. Include repository-level tool
        # configuration and every input to the workflow's path decision.
        return not (
            path.startswith("surfaces/flightdeck-ui/")
            or path in {
                ".github/workflows/docs.yml",
                ".npmrc", ".node-version", ".nvmrc", "package.json", "package-lock.json",
                "surfaces/.npmrc",
                "scripts/ci/ci_inputs.py", "scripts/ci/ci_paths.py",
                "scripts/ci/test_ci_inputs.py", "scripts/ci/test_ci_paths.py",
            }
        )
    # Any workflow or CI script change must fail closed for the affected suite.
    if path.startswith((".github/", "scripts/ci/", "ci/")):
        softmax_mac_ci_files = (
            ".github/workflows/softmax-mac.yml",
    ".github/actions/softmax-ui-setup/action.yml",
    "scripts/ci/test_softmax_ui_shards.py",
            ".github/workflows/softmax-mac-release.yml",
            "scripts/ci/softmax_mac_paths.py",
            "scripts/ci/softmax_mac_main.py",
            "scripts/ci/test_softmax_mac_main.py",
            "scripts/ci/test_softmax_mac_paths.py",
            "scripts/ci/test_ci_tree_hash_mac.py",
        )
        if path in softmax_mac_ci_files:
            return True
        if suite == "go" and path in (
            ".github/workflows/docs.yml",
            ".github/workflows/python.yml",
            ".github/workflows/rust.yml",
            ".github/workflows/apple-check.yml",
            ".github/workflows/apple-runtime-release.yml",
            ".github/workflows/swift.yml",
            ".github/workflows/surface-readiness.yml",
            ".github/workflows/wamr-platforms.yml",
        ):
            return True
        if suite == "python" and path in (
            ".github/workflows/docs.yml",
            ".github/workflows/go.yml",
            ".github/workflows/apple-check.yml",
            ".github/workflows/apple-runtime-release.yml",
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
            ".github/workflows/apple-runtime-release.yml",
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
            ".github/workflows/apple-runtime-release.yml",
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

    # The docs job runs the console tests and their shared UI corpus.
    if path.startswith("tools/console/") and path.endswith((".py", ".js", ".mjs", ".html", ".css", ".json")):
        return True

    if suite == "rust":
        # The AIDE adapter is Python, and its native check runs a compiled guest.
        # The browser core is a standalone crate that compiles in non-Rust files.
        if path.startswith(("surfaces/aide/", "surfaces/browser-runtime/core/")):
            return False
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
        if path.startswith("surfaces/aide/"):
            return False
        # Only rust-deep builds cogletd for the visualizer. The Python gate uses no Rust sources.
        if path.startswith("crates/") and path.endswith(".rs"):
            return True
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
        # Runs codegen, surface-swift and the recorded tool-deferral command.
        if path.startswith("tools/tool-deferral-swift/"):
            return False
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
        # crates/, apps/softmax-mac/Surface/, spec/catalogs/,
        # apps/softmax-mac/tools/runtime-config.schema.json, and provisioning tests.
        # Skip pure docs, standalone surface apps, release/deploy/skills, and pure
        # Mac UI/test directories outside those conformance inputs.
        return path.startswith((
            "surfaces/",
            "deploy/",
            "release/",
            "spikes/",
            "skills/",
            "apps/softmax-mac/Sources/",
            "apps/softmax-mac/Tests/",
            "apps/softmax-mac/UITests/",
            "apps/softmax-mac/DesignSnapshots/",
        ))

    raise ValueError(f"Unknown CI suite: {suite}")


SUITES = ("rust", "apple-check", "go", "python", "swift-codegen", "conformance", "flightdeck")

# docs.yml runs the tools/console Python unit tests (a fast-test leg) only when
# one of these inputs changes. Missing diff evidence fails closed (run).
CONSOLE_PREFIXES = ("tools/console/", "surfaces/observability-ui/")
CONSOLE_FILES = frozenset({
    "apps/softmax-mac/project.yml",
    "apps/softmax-mac/Sources/SoftmaxApp/ConsoleWindow.swift",
    ".github/workflows/docs.yml",
    "scripts/ci/ci_inputs.py",
    "scripts/ci/ci_paths.py",
    "scripts/ci/test_ci_paths.py",
})


def needs_console_tests(paths: list[str] | None) -> bool:
    if paths is None:
        return True
    cleaned = [p for p in paths if p]
    if not cleaned:
        return True
    return any(p in CONSOLE_FILES or p.startswith(CONSOLE_PREFIXES) for p in cleaned)


def needs_suite(suite: str, paths: list[str]) -> bool:
    if suite not in SUITES:
        raise ValueError(f"Unknown CI suite: {suite}")
    cleaned = [p for p in paths if p]
    if not cleaned:
        # Empty diff list fails closed: never skip when we cannot prove scope.
        return True
    return any(not is_skip_safe(suite, p) for p in cleaned)


def changed_paths_from_git(repo: Path, base_sha: str, head_sha: str, *, three_dot: bool = True) -> list[str] | None:
    if not HEX_OID_RE.fullmatch(base_sha) or not HEX_OID_RE.fullmatch(head_sha):
        return None
    base = f"{base_sha}^{{commit}}"
    head = f"{head_sha}^{{commit}}"
    revisions = [f"{base}...{head}"] if three_dot else [base, head]
    result = subprocess.run(
        ["git", "-C", str(repo), "diff", "--name-only", "--no-renames", "-z", *revisions, "--"],
        capture_output=True,
    )
    if result.returncode != 0:
        return None
    raw = result.stdout.decode("utf-8", errors="surrogateescape")
    return [p for p in raw.split("\0") if p]


def changed_paths_from_github_api(
    base_sha: str,
    head_sha: str,
    *,
    repo_slug: str | None = None,
    token: str | None = None,
    api_base: str | None = None,
) -> list[str] | None:
    """Fetch changed paths via GitHub Compare API (works for pull_request and merge_group under contents: read)."""
    if not HEX_OID_RE.fullmatch(base_sha) or not HEX_OID_RE.fullmatch(head_sha):
        return None
    slug = repo_slug if repo_slug is not None else os.environ.get("GITHUB_REPOSITORY", "")
    tok = token if token is not None else os.environ.get("GITHUB_TOKEN", "")
    base_url = (api_base or os.environ.get("GITHUB_API_URL") or "https://api.github.com").rstrip("/")
    if not slug or not tok or "/" not in slug:
        return None
    url = f"{base_url}/repos/{slug}/compare/{base_sha}...{head_sha}"
    req = urllib.request.Request(
        url,
        headers={
            "Authorization": f"Bearer {tok}",
            "Accept": "application/vnd.github+json",
            "X-GitHub-Api-Version": "2022-11-28",
        },
    )
    try:
        with urllib.request.urlopen(req, timeout=15) as resp:
            payload = json.loads(resp.read().decode("utf-8"))
    except Exception:
        return None
    files = payload.get("files")
    if not isinstance(files, list) or len(files) >= 300:
        # GitHub Compare API caps `files` at 300 entries; fail closed on truncation.
        return None
    paths: list[str] = []
    for entry in files:
        if not isinstance(entry, dict):
            return None
        name = entry.get("filename")
        if name:
            paths.append(name)
        prev = entry.get("previous_filename")
        if prev:
            paths.append(prev)
    return paths


def changed_paths(repo: Path, base_sha: str, head_sha: str, *, three_dot: bool = True) -> list[str] | None:
    paths = changed_paths_from_git(repo, base_sha, head_sha, three_dot=three_dot)
    if paths is not None:
        return paths
    if three_dot:
        return changed_paths_from_github_api(base_sha, head_sha)
    return None


def should_run(
    suite: str,
    event: str,
    repo: Path,
    base_sha: str = "",
    head_sha: str = "",
) -> bool:
    if suite not in SUITES:
        raise ValueError(f"Unknown CI suite: {suite}")
    push_diff = suite == "flightdeck" and event == "push"
    if not push_diff and event not in ("pull_request", "merge_group"):
        return True
    paths = changed_paths(repo, base_sha, head_sha, three_dot=not push_diff)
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
    run = should_run(suite, event, Path.cwd(), base_sha, head_sha)
    print("true" if run else "false")
    return 0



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
    "crates/coglet-engine/src/nancanon.rs",
    "crates/coglet-runtime/examples/qualify_apple_guest.rs",
})


def is_mac_tree_input(path: str) -> bool:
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




def needs_deep_mac(paths: list[str] | None) -> bool:
    # Deep checks compile Rust helpers beyond the fast PR selector. Skip only
    # known unrelated inputs. The speech fixture embeds a digest of ADR 0003.
    if paths is None:
        return True
    for path in paths:
        if path.startswith(("tools/console/tests/", "surfaces/observability-ui/test/")):
            continue
        if is_mac_tree_input(path):
            return True
        if path in ROOT_DOCS or path.startswith(DOCS_PREFIXES) or is_hub_non_build_path(path):
            continue
        return True
    return False


# Required qualification files stay regular Git blobs; execution alone may follow
# symlinks. This check is independent of the retired historical ancestry gates.
RUST_QUALIFICATION_INPUTS = (
    'Cargo.lock',
    'coglets/memory/Cargo.lock',
    'coglets/memory/Cargo.toml',
    'coglets/memory/check.py',
    'coglets/memory/runner/Cargo.toml',
    'coglets/memory/runner/tests/native.rs',
    'coglets/memory/runner/tests/native_review.rs',
    'coglets/memory/runner/tests/brain_sync.rs',
    'coglets/memory/runner/tests/compiled.rs',
    'coglets/memory/test_check.py',
    'conformance/impls-surface02-runtime.toml',
    'conformance/tests/test_expect_close.py',
    'crates/coglet-hub/Cargo.toml',
    'crates/coglet-hub/check_r3.py',
    'crates/coglet-hub/test_check_r3.py',
    'crates/coglet-hub/tests/build/qualified-ci.json',
    'crates/coglet-hub/tests/build/r3.rs',
    'crates/coglet-hub/tests/build/r3_guest.rs',
    'crates/coglet-hub/tests/build/r3_live.rs',
    'crates/coglet-hub/tests/build/r3_runtime.rs',
    'crates/coglet-hub/tests/promotion/operator_saga.rs',
    'crates/coglet-hub/tests/promotion/managed_restart.rs',
    'crates/coglet-hub/tests/promotion/retained_restore_crash.rs',
    'crates/coglet-hub/tests/promotion/retained_restore_native.rs',
    'crates/coglet-hub/tests/promotion/retained_restore_signer.rs',
    'crates/coglet-runtime/Cargo.toml',
    'crates/coglet-runtime/src/device/private_publication.rs',
    'crates/coglet-runtime/src/device/private_publication_tests.rs',
    'crates/coglet-runtime/src/execution/private_read.rs',
    'crates/coglet-runtime/src/private_read_component_tests.rs',
    'crates/coglet-runtime/tools/profile_fixture_bridge.py',
    'crates/coglet-runtime/tools/test_profile_fixture_bridge.py',
    'hosted-memory/Cargo.toml',
    'hosted-memory/src/main.rs',
    'hosted-memory/src/service_state.rs',
    'scripts/ci/check_private_foundation.py',
    'scripts/ci/test_private_foundation.py',
)


def validate_rust_inputs(repo: Path, rev: str) -> None:
    if not HEX_OID_RE.fullmatch(rev):
        raise ValueError("qualification source must be an immutable commit SHA")
    for path in RUST_QUALIFICATION_INPUTS:
        entry = subprocess.check_output(
            ["git", "-C", str(repo), "ls-tree", "-z", rev, "--", path]
        ).split(b"\t", 1)
        if (len(entry) != 2 or entry[1] != path.encode() + b"\0"
                or entry[0].split()[:2] not in ([b"100644", b"blob"], [b"100755", b"blob"])):
            raise ValueError(f"required qualification input is not a regular Git blob: {path}")


def compute_tree_hash(repo: Path, rev: str = "HEAD", *, predicate, domain: bytes) -> str:
    """Compute deterministic SHA-256 over all suite-relevant git tree entries at `rev`."""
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
        if predicate(decoded_path):
            matched.append((raw_path, mode, obj_type, oid))

    if not matched:
        raise ValueError(f"no suite input files matched in git tree {rev!r}")

    matched.sort(key=lambda item: item[0])
    digest = hashlib.sha256(domain)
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



def _parse_bool(raw: str) -> bool:
    lowered = raw.strip().lower()
    if lowered == "true":
        return True
    if lowered == "false":
        return False
    raise argparse.ArgumentTypeError(f"expected 'true' or 'false', got {raw!r}")
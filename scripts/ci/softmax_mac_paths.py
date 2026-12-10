#!/usr/bin/env python3
"""Select PR and merge-group changes that exercise the Swift/native runtime boundary.

Rust implementation changes still get apple-check on every PR and merge group, and
the full Mac build on main pushes. Keep this list aligned with the C header
and xcframework producer, not every transitive Rust implementation dependency.
"""
import sys

PREFIXES = (
    "apps/softmax-mac/",
    "surfaces/face-mac/",
    "sdk/surface-swift/",
    "sdk/surface-python/",  # executable behavioral mock in the common app wire proof
    "crates/coglet-runtime/include/",
    # The app now packages the finite installed browser host from coglet-hub.
    "crates/coglet-hub/",
    "crates/coglet-runtime/src/browser_",
    "coglets/speech-echo/",
)
FILES = {
    "crates/coglet-mock/examples/app_surface_peer.rs",
    "crates/coglet-runtime/examples/qualify_apple_guest.rs",
    "crates/coglet-runtime/src/ffi.rs",
    "crates/coglet-runtime/src/surface.rs",
    "crates/coglet-runtime/src/lib.rs",
    "crates/coglet-runtime/Cargo.toml",
    "crates/coglet-runtime/cbindgen.toml",
    "spikes/cross-engine-hash/host-wasmtime/src/nancanon.rs",
    "docs/adr/0003-determinism-rules.md",
    "spec/tests/reference_cddl.py",
    "spec/tests/reference_cddl.rb",
    "scripts/build-runtime-xcframework.sh",
    "scripts/ci/softmax_mac_paths.py",
    "scripts/ci/test_softmax_mac_paths.py",
    "scripts/ci/softmax_mac_tree_hash.py",
    "scripts/ci/test_softmax_mac_tree_hash.py",
    ".github/workflows/softmax-mac.yml",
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
    "spikes/cross-engine-hash/host-wasmtime/src/nancanon.rs",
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


if __name__ == "__main__":
    # NUL-delimited Git names preserve spaces/newlines and include deletions.
    paths = sys.stdin.buffer.read().decode("utf-8", errors="surrogateescape").split("\0")
    args = set(sys.argv[1:])
    if len(args - {"--xcframework", "--ui-app"}) > 0 or len(args) > 1:
        sys.stderr.write(f"Usage: {sys.argv[0]} [--xcframework | --ui-app]\n")
        raise SystemExit(2)
    if "--xcframework" in args:
        selector = needs_xcframework
    elif "--ui-app" in args:
        selector = needs_ui_app
    else:
        selector = needs_mac
    print(str(selector(paths)).lower())

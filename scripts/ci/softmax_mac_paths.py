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


def is_mac_path(path):
    return bool(path) and (path in FILES or path.startswith(PREFIXES))


def is_xcframework_path(path):
    return bool(path) and (
        path in XCFRAMEWORK_FILES or path.startswith(XCFRAMEWORK_PREFIXES)
    )


def needs_mac(paths):
    return any(is_mac_path(path) for path in paths)


def needs_xcframework(paths):
    return any(is_xcframework_path(path) for path in paths)


if __name__ == "__main__":
    # NUL-delimited Git names preserve spaces/newlines and include deletions.
    paths = sys.stdin.buffer.read().decode("utf-8", errors="surrogateescape").split("\0")
    selector = needs_xcframework if "--xcframework" in sys.argv[1:] else needs_mac
    print(str(selector(paths)).lower())

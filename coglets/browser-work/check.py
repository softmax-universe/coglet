#!/usr/bin/env python3
"""Focused guest/SDK execution, not joined custody or native browser proof."""
import hashlib
import os
from pathlib import Path
import shutil
import subprocess

ROOT = Path(__file__).resolve().parents[2]
GUEST = ROOT / "coglets/browser-work"


def run(args, **kwargs):
    subprocess.run(args, cwd=ROOT, check=True, **kwargs)


def main():
    run(["cargo", "test", "--locked", "--manifest-path", str(GUEST / "Cargo.toml")])
    # Freeze path remapping for the artifact build, including dependencies:
    # panic locations otherwise embed each worker's absolute checkout/Cargo home
    # and identical reviewed source produces a different deployment digest.
    guest_env = dict(os.environ)
    guest_env.pop("RUSTFLAGS", None)
    guest_env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join([
        f"--remap-path-prefix={ROOT}=/coglet",
        f"--remap-path-prefix={Path(os.environ.get('CARGO_HOME', Path.home() / '.cargo')).resolve()}=/cargo",
    ])
    # A plain cargo build leaves Wasm memory unbounded and is NOT admissible.
    run(["cargo", "rustc", "--locked", "--manifest-path", str(GUEST / "Cargo.toml"),
         "--release", "--target", "wasm32-wasip1", "--lib", "--", "-C",
         "link-arg=--max-memory=16777216"], env=guest_env)
    target = Path(os.environ.get("CARGO_TARGET_DIR", GUEST / "target"))
    if not target.is_absolute():
        target = ROOT / target
    raw_wasm = target / "wasm32-wasip1/release/coglet_browser_work.wasm"
    # Never mutate Cargo's output: a later up-to-date build would reuse already
    # transformed bytes and could not establish the original compiler artifact.
    wasm = target / "browser-work-qualified/coglet_browser_work.wasm"
    wasm.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(raw_wasm, wasm)
    run(["cargo", "run", "--quiet", "--locked", "-p", "coglet-runtime", "--features",
         "native-engine", "--example", "qualify_apple_guest", "--", str(wasm)])
    print("compiled guest SHA-256:", hashlib.sha256(wasm.read_bytes()).hexdigest(), flush=True)
    env = dict(os.environ, COGLET_BROWSER_WORK_WASM=str(wasm))
    run(["cargo", "test", "--locked", "-p", "coglet-runtime", "--features",
         "native-engine,device", "--lib",
         "compiled_browser_guest_reads_large_inbox_and_seeks_later_receipt",
         "--", "--ignored", "--nocapture"], env=env)


if __name__ == "__main__":
    main()

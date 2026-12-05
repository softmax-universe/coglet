#!/usr/bin/env python3
"""Focused compiled guest/local custody checks, not native browser proof."""
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
GUEST = ROOT / "coglets/browser-work"


def run(args, **kwargs):
    subprocess.run(args, cwd=ROOT, check=True, **kwargs)


def build(qualifier=None):
    # Remove absolute panic/source path strings. This is not a claim that Cargo's
    # path-package crate disambiguators or code layout are byte-reproducible.
    # Each reviewed deployment must pin the actual qualified bytes it installs.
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
    if qualifier is None:
        run(["cargo", "run", "--quiet", "--locked", "-p", "coglet-runtime", "--features",
             "native-engine", "--example", "qualify_apple_guest", "--", str(wasm)])
    else:
        run([str(qualifier), str(wasm)])
    print("compiled guest SHA-256:", hashlib.sha256(wasm.read_bytes()).hexdigest(), flush=True)
    return wasm


def main():
    run(["cargo", "test", "--locked", "--manifest-path", str(GUEST / "Cargo.toml")])
    wasm = build()
    env = dict(os.environ, COGLET_BROWSER_WORK_WASM=str(wasm))
    run(["cargo", "test", "--locked", "-p", "coglet-runtime", "--features",
         "native-engine,device", "--lib",
         "compiled_browser_guest_reads_large_inbox_and_seeks_later_receipt",
         "--", "--ignored", "--nocapture"], env=env)
    if sys.platform == "linux":
        run(["cargo", "test", "--locked", "-p", "coglet-runtime", "--features",
             "native-engine,private-ownership-foundation", "--test", "device_lifecycle",
             "signed_compiled_browser_joins_opaque_store_custody", "--", "--ignored",
             "--nocapture"], env=env)
    else:
        print("signed local Store/runtime composition is Linux-only; not executed", flush=True)


if __name__ == "__main__":
    main()

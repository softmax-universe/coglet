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


def build(qualifier=None, *, guest=GUEST, name="coglet_browser_work",
          max_memory=16777216, qualified="browser-work-qualified"):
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
    run(["cargo", "rustc", "--locked", "--manifest-path", str(guest / "Cargo.toml"),
         "--release", "--target", "wasm32-wasip1", "--lib", "--", "-C",
         f"link-arg=--max-memory={max_memory}"], env=guest_env)
    target = Path(os.environ.get("CARGO_TARGET_DIR", guest / "target"))
    if not target.is_absolute():
        target = ROOT / target
    raw_wasm = target / f"wasm32-wasip1/release/{name}.wasm"
    # Never mutate Cargo's output: a later up-to-date build would reuse already
    # transformed bytes and could not establish the original compiler artifact.
    wasm = target / qualified / f"{name}.wasm"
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
    face = build(guest=ROOT / "coglets/face", name="coglet_face",
                 max_memory=67108864, qualified="face-work-qualified")
    env = dict(os.environ, COGLET_BROWSER_WORK_WASM=str(wasm), COGLET_FACE_WASM=str(face))
    run(["cargo", "test", "--locked", "-p", "coglet-runtime", "--features",
         "native-engine,device", "--lib",
         "compiled_browser_guest_reads_large_inbox_and_seeks_later_receipt",
         "--", "--ignored", "--nocapture"], env=env)
    if sys.platform in ("linux", "darwin"):
        run(["cargo", "test", "--locked", "-p", "coglet-runtime", "--features",
             "native-engine,private-ownership-foundation,coglet-hub/private-ownership-foundation", "--lib",
             "compiled_face_first_request_held_detached_", "--", "--ignored",
             "--nocapture", "--test-threads=1"], env=env)
        run(["cargo", "test", "--locked", "-p", "coglet-runtime", "--features",
             "native-engine,private-ownership-foundation,coglet-hub/private-ownership-foundation", "--test",
             "browser_native_custody" if sys.platform == "darwin" else "device_lifecycle",
             "browser_", "--", "--ignored",
             "--nocapture", "--test-threads=1"], env=env)
    else:
        print("signed local Store/runtime composition requires Linux or macOS; not executed", flush=True)


if __name__ == "__main__":
    main()
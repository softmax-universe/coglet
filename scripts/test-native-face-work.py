#!/usr/bin/env python3
"""Run the compiled Face/two-native-daemon WorkRouter regression.

Requires Rust wasm32-wasip1 and WAMR build prerequisites. No provider credentials,
Mac UI, real microphone or private data. The second daemon hosts a synthetic WAT
executor, NOT FastLoop/Memory. This is not Steel-Thread product qualification.
"""
import os
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parents[1]
TEST = "installed_slice::compiled_face::compiled_face_work_intent_crosses_distinct_sources_and_native_peered_executor"


def main():
    env = dict(os.environ)
    target = Path(env.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
    env.update(CARGO_TARGET_DIR=str(target), CARGO_INCREMENTAL="0",
               CARGO_PROFILE_DEV_DEBUG="0", CARGO_PROFILE_TEST_DEBUG="0")

    def run(*args, environment=env):
        subprocess.run(args, cwd=ROOT, env=environment, check=True)

    run("cargo", "build", "--locked", "-p", "coglet-runtime", "--features",
        "native-engine", "--bin", "cogletd", "--example", "qualify_apple_guest")
    guest_target = target / "native-face-work-guest"
    guest_env = dict(env, CARGO_TARGET_DIR=str(guest_target))
    run("cargo", "rustc", "--locked", "--manifest-path", "coglets/face/Cargo.toml",
        "--release", "--target", "wasm32-wasip1", "--lib", "--", "-C",
        "link-arg=--max-memory=16777216", environment=guest_env)
    guest = guest_target / "wasm32-wasip1/release/coglet_face.wasm"
    run(str(target / "debug/examples/qualify_apple_guest"), str(guest))
    env.update(COGLET_FACE_WASM=str(guest), COGLETD=str(target / "debug/cogletd"))
    # Explicit ignored selector: ordinary Cargo discovery does not run native
    # subprocess prerequisites. Exact + nonzero inventory prevent an empty pass.
    listing = subprocess.check_output(
        ["cargo", "test", "--locked", "-p", "coglet-hub", "--test", "work_router",
         TEST, "--", "--ignored", "--exact", "--list"], cwd=ROOT, env=env, text=True)
    if f"{TEST}: test" not in listing.splitlines():
        raise RuntimeError("compiled Face native regression missing from test inventory")
    run("cargo", "test", "--locked", "-p", "coglet-hub", "--test", "work_router",
        TEST, "--", "--ignored", "--exact", "--nocapture")


if __name__ == "__main__":
    main()

#!/usr/bin/env python3
"""Real Swift SDK -> signed Rust runtime/original TLS control fixture (macOS).

No provider-service acceptance, browser enrollment, RuntimeHost activation or
process-loss qualification is implied. Uses disposable test signing identities.
"""
import os
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
PACKAGE = ROOT / "sdk/surface-swift"


def run(args, **kwargs):
    subprocess.run([str(a) for a in args], cwd=ROOT, check=True, **kwargs)


def main():
    if sys.platform != "darwin":
        raise SystemExit("native Swift/Rust control fixture requires macOS")
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
    target.mkdir(parents=True, exist_ok=True)
    run(["swift", "build", "--package-path", PACKAGE, "--jobs", "2"])
    products = PACKAGE / ".build/out/Products/Debug"
    if not products.is_dir():
        products = PACKAGE / ".build/debug"
    modules = products if (products / "CogletSurface.swiftmodule").exists() else products / "Modules"
    archives = [products / f"lib{name}.a" for name in ("CogletSurface", "CogletTypes")]
    if not all(p.exists() for p in archives):
        archives = [p for name in ("CogletSurface", "CogletTypes")
                    for p in sorted((products / f"{name}.build").glob("*.o"))]
        if not archives:
            raise SystemExit("missing actual Swift package link objects")
    library = target / "libNativeControlInterop.dylib"
    run(["swiftc", "-emit-library", "-module-name", "NativeControlInterop", "-I", modules,
         PACKAGE / "Tests/NativeControlInterop.swift", *archives, "-o", library])
    # Reuse the existing bounded/canonical guest qualification recipe. Never
    # transform Cargo's original artifact or read a concurrently qualified copy.
    sys.path.insert(0, str(ROOT / "coglets/browser-work"))
    from check import build
    browser = build()
    face = build(guest=ROOT / "coglets/face", name="coglet_face",
                 max_memory=67108864, qualified="face-work-qualified")
    run(["cargo", "build", "--locked", "-p", "coglet-runtime", "--features",
         "native-engine,browser-provider-native", "--bin", "coglet-runtime-git-validator"])
    env = dict(os.environ, COGLET_BROWSER_WORK_WASM=str(browser), COGLET_FACE_WASM=str(face),
               COGLET_SIGNED_TEST_VALIDATOR=str(target / "debug/coglet-runtime-git-validator"),
               COGLET_SWIFT_CONTROL_DYLIB=str(library))

    run(["cargo", "test", "--locked", "-p", "coglet-runtime", "--features",
         "native-engine,browser-provider-native", "--lib", "original_control_", "--",
         "--ignored", "--nocapture", "--test-threads=1"], env=env)


if __name__ == "__main__":
    main()

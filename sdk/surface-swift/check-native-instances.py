#!/usr/bin/env python3
"""Link Swift TransportTests to the actual native runtime (fixture data only)."""
import os
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]


def run(args, **kwargs):
    subprocess.run([str(a) for a in args], cwd=ROOT, check=True, **kwargs)


def main():
    if sys.platform not in ("darwin", "linux"):
        raise SystemExit("native instance qualification requires macOS or Linux")
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
    run(["cargo", "build", "--locked", "-p", "coglet-runtime", "--lib",
         "--no-default-features", "--features", "native-engine,ffi-test-hooks"])
    suffix = "dylib" if sys.platform == "darwin" else "so"
    library = target / "debug" / f"libcoglet_runtime.{suffix}"
    if not library.is_file():
        raise SystemExit(f"missing actual native runtime: {library}")
    env = dict(os.environ, COGLET_EMBEDDED_FIXTURE_ROOT=str(ROOT))
    # Link-time symbols, not dlopen/dlsym or callback-only runtime substitutes.
    run(["swift", "test", "--package-path", ROOT / "sdk/surface-swift", "--jobs", "2",
         "-Xswiftc", "-DCOGLET_EMBEDDED_NATIVE_TESTS", "-Xlinker", str(library),
         "-Xlinker", "-rpath", "-Xlinker", str(library.parent),
         "--filter", "TransportTests"], env=env)
    run(["cargo", "test", "--locked", "-p", "coglet-runtime", "--no-default-features",
         "--features", "native-engine,ffi-test-hooks", "--test", "native", "embedded_instances"])


if __name__ == "__main__":
    main()

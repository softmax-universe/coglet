#!/usr/bin/env python3
"""Run independent Python unittest modules in parallel OS processes.

Discovers every ``test_*.py`` file in the target directory and executes each
module via ``python3 -m unittest discover -s <dir> -p <file> -v`` in its own
isolated subprocess across up to 8 workers. Fails closed if no modules are
found, if any module exits non-zero, or if a module runs zero tests.
"""
from concurrent.futures import ThreadPoolExecutor, as_completed
import os
from pathlib import Path
import re
import subprocess
import sys
import time

RAN_RE = re.compile(r"^Ran (\d+) tests? in ", re.M)


def run_module(directory, filename):
    start = time.monotonic()
    proc = subprocess.run(
        [sys.executable, "-m", "unittest", "discover", "-s", str(directory), "-p", filename, "-v"],
        capture_output=True,
        text=True,
        check=False,
    )
    elapsed = time.monotonic() - start
    combined = (proc.stdout or "") + "\n" + (proc.stderr or "")
    matches = RAN_RE.findall(combined)
    ran = int(matches[-1]) if matches else 0
    ok = proc.returncode == 0 and ran > 0
    return filename, ran, ok, elapsed, proc.returncode, proc.stdout, proc.stderr


def main(argv=None):
    args = list(sys.argv[1:] if argv is None else argv)
    if len(args) != 1:
        raise SystemExit("usage: run_unittest_parallel.py <test-dir>")
    directory = Path(args[0]).resolve()
    files = sorted(p.name for p in directory.glob("test_*.py") if p.is_file())
    if not files:
        raise RuntimeError(f"no test_*.py modules found in {directory}")

    # Schedule known-heaviest modules first so parallel workers finish evenly.
    priority = {
        "test_hub.py": 0,
        "test_companion.py": 1,
        "test_surface02.py": 2,
        "test_presence.py": 3,
        "test_abi.py": 4,
    }
    files.sort(key=lambda name: (priority.get(name, 10), name))
    max_workers = min(os.cpu_count() or 1, 8, len(files))
    started = time.monotonic()
    print(
        f"run_unittest_parallel: running {len(files)} modules in {directory} "
        f"with {max_workers} processes",
        flush=True,
    )
    total_tests = 0
    failures = []
    with ThreadPoolExecutor(max_workers=max_workers) as pool:
        futures = [pool.submit(run_module, directory, f) for f in files]
        for fut in as_completed(futures):
            filename, ran, ok, elapsed, rc, out, err = fut.result()
            if not ok:
                failures.append((filename, ran, rc, elapsed, out, err))
                print(f"FAIL {filename} (ran={ran}, exit={rc}, {elapsed:.2f}s)", flush=True)
            else:
                total_tests += ran
                print(f"ok   {filename} ({ran} tests, {elapsed:.2f}s)", flush=True)

    if failures:
        for filename, ran, rc, elapsed, out, err in failures:
            print(f"\n=== FAILURE {filename} (ran={ran}, exit={rc}, {elapsed:.2f}s) ===", file=sys.stderr)
            if out:
                print(out, file=sys.stderr)
            if err:
                print(err, file=sys.stderr)
        raise RuntimeError(f"{len(failures)} of {len(files)} test modules failed")
    elapsed_total = time.monotonic() - started
    print(
        f"run_unittest_parallel: {total_tests} tests passed across {len(files)} "
        f"modules in {elapsed_total:.2f}s",
        flush=True,
    )


if __name__ == "__main__":
    main()

#!/usr/bin/env python3
"""Process-isolated parallel Rust test runner for WAMR/daemon-heavy suites.

Runs compiled Rust test binaries across a bounded pool of separate OS processes
with ``--test-threads=1`` inside each process so WAMR's process-global RUNTIME
mutex never contends across threads. Heavy integration binaries
(per-crate domain harnesses such as ``native``, ``device``, ``promotion``) are partitioned into deterministic
round-robin ``--exact`` shards; all other binaries run intact as one isolated
process each so ``OnceLock`` fixtures are not duplicated unnecessarily.

Fails closed if any shard fails or reports fewer passed tests than discovered.
"""
from concurrent.futures import ThreadPoolExecutor, as_completed
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[2]
RESULT_RE = re.compile(r"test result: ok\. (\d+) passed; 0 failed; (\d+) ignored;")

# Heavy integration binaries worth sharding across processes, with priority order.
SHARD_CONFIG = {
    "native": (0, 8),
    "device": (1, 8),
    "promotion": (1, 8),
    "work": (1, 8),
    "integration": (2, 8),
}
PRIORITY_BINARIES = {
    "native_operational": 2,
    "coglet_runtime": 3,
}


def parse_terse_list(output):
    """Extract runnable test names from ``<exe> --list --format=terse``."""
    tests = []
    for line in output.splitlines():
        if line.endswith(": test"):
            tests.append(line.removesuffix(": test"))
        elif line.endswith(": benchmark"):
            continue
        elif line.strip():
            raise ValueError(f"unexpected --list --format=terse line: {line!r}")
    return tests


def rustc_lib_dirs(cwd=ROOT):
    """Return Rust sysroot and target lib dirs so proc-macro test binaries find libstd."""
    sysroot = subprocess.check_output(["rustc", "--print", "sysroot"], cwd=cwd, text=True).strip()
    target_libdir = subprocess.check_output(["rustc", "--print", "target-libdir"], cwd=cwd, text=True).strip()
    return [target_libdir, str(Path(sysroot) / "lib")]


def test_env(manifest_dir, lib_dirs):
    env = dict(os.environ)
    env["CARGO_MANIFEST_DIR"] = str(manifest_dir)
    var = "DYLD_FALLBACK_LIBRARY_PATH" if sys.platform == "darwin" else "LD_LIBRARY_PATH"
    existing = env.get(var, "")
    parts = [*lib_dirs, existing] if existing else list(lib_dirs)
    env[var] = ":".join(parts)
    return env


def discover_executables(cargo_args, cwd=ROOT):
    """Build test binaries once and collect exact Cargo compiler-artifact paths."""
    cmd = ["cargo", "test", "--no-run", "--message-format=json", *cargo_args]
    proc = subprocess.run(cmd, cwd=cwd, stdout=subprocess.PIPE, text=True, check=False)
    if proc.returncode != 0:
        raise RuntimeError(f"cargo test --no-run failed (exit {proc.returncode})")
    executables = []
    seen = set()
    for line in proc.stdout.splitlines():
        line = line.strip()
        if not line.startswith("{"):
            continue
        msg = json.loads(line)
        if msg.get("reason") != "compiler-artifact":
            continue
        if not msg.get("profile", {}).get("test"):
            continue
        exe = msg.get("executable")
        if not exe or exe in seen:
            continue
        seen.add(exe)
        target = msg.get("target", {}).get("name", Path(exe).name)
        manifest_path = msg.get("manifest_path")
        manifest_dir = Path(manifest_path).parent if manifest_path else Path(cwd)
        executables.append((target, exe, manifest_dir))
    if not executables:
        raise RuntimeError("cargo test --no-run produced no test executables")
    return executables


def list_tests(exe, extra_libtest_args=(), cwd=ROOT, env=None):
    """Discover non-ignored tests in one executable, honoring skip arguments."""
    cmd = [exe, "--list", "--format=terse", *extra_libtest_args]
    proc = subprocess.run(cmd, cwd=cwd, env=env, capture_output=True, text=True, check=False)
    if proc.returncode != 0:
        raise RuntimeError(f"{exe} --list failed (exit {proc.returncode}): {proc.stderr}")
    ign_cmd = [exe, "--list", "--format=terse", "--ignored", *extra_libtest_args]
    ign_proc = subprocess.run(ign_cmd, cwd=cwd, env=env, capture_output=True, text=True, check=False)
    if ign_proc.returncode != 0:
        raise RuntimeError(f"{exe} --list --ignored failed (exit {ign_proc.returncode}): {ign_proc.stderr}")
    ignored = set(parse_terse_list(ign_proc.stdout))
    return [name for name in parse_terse_list(proc.stdout) if name not in ignored]


def partition_round_robin(tests, shard_count):
    """Deterministically split sorted tests into non-empty round-robin shards."""
    ordered = sorted(tests)
    count = max(1, min(shard_count, len(ordered)))
    return [ordered[i::count] for i in range(count)]


def run_task(label, exe, selected_tests, expected_count, extra_libtest_args=(), cwd=ROOT, env=None):
    """Execute one binary or --exact shard in an isolated single-threaded process."""
    start = time.monotonic()
    if selected_tests is not None:
        cmd = [exe, "--exact", *selected_tests, "--test-threads=1"]
    else:
        cmd = [exe, "--test-threads=1", *extra_libtest_args]
    proc = subprocess.run(cmd, cwd=cwd, env=env, capture_output=True, text=True, check=False)
    elapsed = time.monotonic() - start
    matches = RESULT_RE.findall(proc.stdout)
    passed = int(matches[-1][0]) if matches else -1
    ok = proc.returncode == 0 and passed == expected_count
    return label, expected_count, passed, ok, elapsed, proc.returncode, proc.stdout, proc.stderr


def has_target_filter(cargo_args):
    """True when caller selected specific targets (so --doc should not be added)."""
    target_flags = {"--test", "--lib", "--bin", "--bins", "--example", "--examples", "--bench", "--benches"}
    return any(arg in target_flags or any(arg.startswith(f + "=") for f in target_flags) for arg in cargo_args)


def run_parallel(cargo_args, extra_libtest_args=(), workers=None, cwd=ROOT, include_doc=True):
    started = time.monotonic()
    lib_dirs = rustc_lib_dirs(cwd=cwd)
    executables = discover_executables(cargo_args, cwd=cwd)
    max_workers = workers or min(os.cpu_count() or 1, 8)
    tasks = []
    total_discovered = 0
    for target, exe, manifest_dir in executables:
        env = test_env(manifest_dir, lib_dirs)
        tests = list_tests(exe, extra_libtest_args=extra_libtest_args, cwd=manifest_dir, env=env)
        if not tests:
            continue
        total_discovered += len(tests)
        if target in SHARD_CONFIG:
            priority, shard_cap = SHARD_CONFIG[target]
            shards = partition_round_robin(tests, min(shard_cap, max_workers))
            for idx, shard in enumerate(shards):
                tasks.append((priority, f"{target}[{idx + 1}/{len(shards)}]", exe, shard, len(shard), manifest_dir, env))
        else:
            priority = PRIORITY_BINARIES.get(target, 4)
            tasks.append((priority, target, exe, None, len(tests), manifest_dir, env))
    if not tasks:
        raise RuntimeError("discovered 0 tests across compiled executables")
    tasks.sort(key=lambda item: (item[0], -item[4], item[1]))
    print(
        f"cargo_test_parallel: running {total_discovered} tests across {len(tasks)} "
        f"isolated processes (max_workers={max_workers})",
        flush=True,
    )
    failures = []
    total_passed = 0
    with ThreadPoolExecutor(max_workers=max_workers) as pool:
        futures = [
            pool.submit(run_task, label, exe, selected, expected, extra_libtest_args, manifest_dir, env)
            for _, label, exe, selected, expected, manifest_dir, env in tasks
        ]
        for fut in as_completed(futures):
            label, expected, passed, ok, elapsed, rc, out, err = fut.result()
            if not ok:
                failures.append((label, expected, passed, rc, elapsed, out, err))
                print(
                    f"FAIL [{label}] passed={passed}/{expected} exit={rc} ({elapsed:.2f}s)",
                    flush=True,
                )
            else:
                total_passed += passed
                if elapsed >= 5.0:
                    print(f"ok   [{label}] {passed} passed ({elapsed:.2f}s)", flush=True)

    if failures:
        for label, expected, passed, rc, elapsed, out, err in failures:
            print(
                f"\n=== FAILURE [{label}] passed={passed}/{expected} exit={rc} ({elapsed:.2f}s) ===",
                file=sys.stderr,
            )
            if out:
                print(out, file=sys.stderr)
            if err:
                print(err, file=sys.stderr)
        raise RuntimeError(f"{len(failures)} of {len(tasks)} test processes failed")
    if total_passed != total_discovered:
        raise RuntimeError(f"passed {total_passed} != discovered {total_discovered}")

    if include_doc and not has_target_filter(cargo_args):
        doc_cmd = ["cargo", "test", "--doc", *cargo_args]
        if extra_libtest_args:
            doc_cmd.extend(["--", *extra_libtest_args])
        subprocess.run(doc_cmd, cwd=cwd, check=True)

    total = time.monotonic() - started
    print(
        f"cargo_test_parallel: {total_passed} passed, 0 failed across {len(tasks)} "
        f"processes in {total:.2f}s",
        flush=True,
    )


def main(argv=None):
    args = list(sys.argv[1:] if argv is None else argv)
    use_quarantine = False
    workers = None
    cargo_args = []
    i = 0
    while i < len(args):
        if args[i] == "--quarantine":
            use_quarantine = True
            i += 1
        elif args[i] == "--workers":
            workers = int(args[i + 1])
            i += 2
        elif args[i] == "--":
            cargo_args.extend(args[i + 1 :])
            break
        else:
            cargo_args.append(args[i])
            i += 1
    extra = []
    if use_quarantine:
        q_out = subprocess.check_output(
            [sys.executable, str(ROOT / "scripts/ci/quarantine.py"), "rust-args"],
            cwd=ROOT,
            text=True,
        )
        extra = [line for line in q_out.splitlines() if line]
        if extra:
            print(f"quarantined (skipped): {' '.join(extra)}", flush=True)
    run_parallel(cargo_args, extra_libtest_args=extra, workers=workers)


if __name__ == "__main__":
    main()

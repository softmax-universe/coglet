#!/usr/bin/env python3
"""Run finite router-composition guard mutants in an isolated checkout/target.

Requires committed source and an existing empty scratch destination. No shared
writable Cargo cache: optionally copy a completed target tree before the run.
Logs retain each mutation and actual failing native test. Compilation failures
are not killed mutants. Run the positive target on the same head first.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--scratch", type=Path, required=True)
    parser.add_argument("--test-tmp", type=Path, required=True)
    parser.add_argument("--copy-target", action="store_true")
    args = parser.parse_args()
    source = Path(__file__).resolve().parents[3]
    # tools/ -> coglet-runtime/ -> crates/ -> repository/
    scratch = args.scratch.resolve()
    scratch.mkdir(parents=True, exist_ok=False)
    checkout = scratch / "checkout"
    subprocess.run(["git", "clone", "--shared", "--no-hardlinks", str(source), str(checkout)], check=True)
    head = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=source, text=True).strip()
    subprocess.run(["git", "checkout", "--detach", head], cwd=checkout, check=True)
    target = scratch / "target"
    if args.copy_target:
        subprocess.run(["cp", "-a", "--reflink=auto", str(source / "target"), str(target)], check=True)
    env = dict(os.environ, CARGO_TARGET_DIR=str(target), TMPDIR=str(args.test_tmp.resolve()), RUST_TEST_THREADS="1")
    service = checkout / "crates/coglet-runtime/src/device/service.rs"
    adapters = checkout / "crates/coglet-runtime/src/device/adapters.rs"
    construction = checkout / "crates/coglet-runtime/src/device/construction.rs"
    bindings = checkout / "crates/coglet-runtime/src/device/device_adapters.rs"
    originals = {p: p.read_text() for p in [service, adapters, construction, bindings]}
    mutants = [
        ("skip-owner-check", bindings,
         'if !grants.is_object() || grants["coglet"] != adapter.coglet {',
         'if !grants.is_object() {'),
        ("cross-target-grant-inheritance", service,
         '.adapters\n            .get(target)', '.adapters\n            .values().next()'),
        ("singleton-only-resolver", service,
         '.and_then(|(adapter, _)| adapter.grants.as_ref())',
         '.and_then(|_| None::<&Value>)'),
        ("global-started-flag", adapters,
         'if !started.insert(coglet.to_owned()) {',
         'if !started.is_empty() || !started.insert(coglet.to_owned()) {'),
        ("partial-exposure-before-policy-preflight", construction,
         'if !handler.inner.adapters.is_empty() {', 'if false {'),
    ]
    outcomes = []
    for name, path, old, new in mutants:
        for p, text in originals.items():
            p.write_text(text)
        if path.read_text().count(old) != 1:
            raise RuntimeError(f"{name}: mutation seam not unique")
        path.write_text(path.read_text().replace(old, new))
        command = ["cargo", "test", "--locked", "-p", "coglet-runtime", "--features", "native-engine",
                   "--test", "device", "multi_adapter_daemon::"]
        log = scratch / f"{name}.log"
        with log.open("w") as output:
            output.write(f"head={head}\nmutant={name}\nreplace={old!r}\nwith={new!r}\n")
            output.flush()
            run = subprocess.run(command, cwd=checkout, env=env, stdout=output, stderr=subprocess.STDOUT, timeout=600)
        text = log.read_text()
        killed = run.returncode != 0 and "test result: FAILED" in text and "two_native_adapters_signed_install_sigkill_resume_and_startup_refusals ... FAILED" in text
        outcomes.append({"mutant": name, "killed_by_native_test": killed, "exit_code": run.returncode, "log": str(log)})
        print(json.dumps(outcomes[-1]), flush=True)
        if not killed:
            raise RuntimeError(f"{name}: survived or failed before executing the named test: {log}")
    for p, text in originals.items():
        p.write_text(text)
    result = {"head": head, "mutants": outcomes}
    (scratch / "results.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result), flush=True)


if __name__ == "__main__":
    main()

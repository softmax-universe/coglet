#!/usr/bin/env python3
"""Opt-in, non-required R3 recurrence capture, never retry-to-green or closure.

Each sample executes the unmodified full publication inventory and its native
runtime. The second architecture verifies every downloaded byte before use and
pairs every sample with the original required aggregator. Required component
qualification remains in rust.yml. No credentials or GITHUB identities are made
here; the workflow supplies its actual identity and read-only publication token.
"""
import datetime
import importlib.util
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
CHECK = ROOT / "crates/coglet-hub/check_r3.py"
spec = importlib.util.spec_from_file_location("r3_check", CHECK)
assert spec is not None and spec.loader is not None
check = importlib.util.module_from_spec(spec)
spec.loader.exec_module(check)
SAMPLES = 20  # policy-selected finite bound; never workflow inputs.repeats


def identity():
    for key in ("GITHUB_SHA", "GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT"):
        if not os.environ[key]:
            raise ValueError(f"missing {key}")
    actual = check.identity()
    assert os.environ["GITHUB_SHA"] == actual[0], "checkout must be exact event source"
    return actual


def external(root):
    root = Path(root).absolute()
    assert not root.is_symlink(), "capture root must not be a symlink"
    resolved = root.resolve()
    if resolved == ROOT or ROOT in resolved.parents:
        raise ValueError("capture evidence must be outside the checkout")
    return resolved


def now():
    return datetime.datetime.now(datetime.timezone.utc).isoformat()


def append(path, row):
    # Exclusive ownership of this fresh capture tree; no concurrent writers.
    with path.open("a", encoding="utf-8") as f:
        f.write(json.dumps(row, sort_keys=True) + "\n")
        f.flush()
        os.fsync(f.fileno())


def complete(path, source):
    with path.open("x", encoding="utf-8") as f:
        json.dump(dict(head=source[0], run_id=source[1], run_attempt=source[2], samples=SAMPLES), f)
        f.write("\n")
        f.flush()
        os.fsync(f.fileno())


def invoke(root, arch, index, args, env, runner, manifest=None):
    start = now()
    argv = [sys.executable, str(CHECK), *args]
    code = None
    try:
        result = runner(argv, cwd=ROOT, env=env)
        code = result.returncode
        result.check_returncode()
    finally:
        append(root / f"ledger-{arch}.jsonl", dict(index=index, argv=argv, start=start, end=now(), returncode=code,
               manifest_sha256=check.digest(manifest) if code == 0 and manifest is not None and manifest.is_file() else None))


def runtime_env(publication, runtime):
    env = os.environ.copy()
    env.pop("GH_TOKEN", None)
    env.pop("GITHUB_TOKEN", None)
    env["COGLET_R3_PUBLICATION_DIR"] = str(publication)
    env["COGLET_R3_RUNTIME_DIR"] = str(runtime)
    return env


def sample_dirs(root):
    samples = root / "samples"
    assert samples.is_dir() and not samples.is_symlink()
    assert {p.name for p in samples.iterdir()} == {f"{i:02}" for i in range(1, SAMPLES + 1)}
    assert all(p.is_dir() for p in samples.iterdir())
    assert not any(p.is_symlink() for p in samples.rglob("*"))
    return [samples / f"{i:02}" for i in range(1, SAMPLES + 1)]


def verify_samples(root, arches, source):
    """Independently authenticate bytes and sample bindings, not completion flags."""
    publications = set()
    for sample in sample_dirs(root):
        required = {"publication", *(f"r3-runtime-{arch}" for arch in arches)}
        diagnostics = {f"r3-runtime-{arch}-diagnostics" for arch in arches}
        actual = {p.name for p in sample.iterdir()}
        assert required <= actual <= required | diagnostics
        # The original runtime persists optional diagnostic siblings even on
        # success. They authorize nothing and never enter seals or pair roots.
        assert all((sample / name).is_dir() for name in actual & diagnostics)
        publication = sample / "publication"
        m = check.verify_manifest(publication, check.publication_files(publication), *source)
        assert m["arch"] == "x86_64"
        check.validate_report((publication / "build.log").read_text(), check.BUILD_TESTS)
        pin = check.digest(publication / "publication.json")
        assert pin not in publications, "copied publication is not another invocation"
        publications.add(pin)
        for arch in arches:
            runtime = sample / f"r3-runtime-{arch}"
            m = check.verify_manifest(runtime, check.RUNTIME_FILES, *source)
            assert m["arch"] == arch
            check.validate_report((runtime / "runtime.log").read_text(), check.RUNTIME_TESTS)
            r = json.loads((runtime / "runtime.json").read_text())
            for key, file in [("publication_sha256", "publication.json"), ("setup_sha256", "runtime-setup.json"), ("wasm_sha256", "step.wasm")]:
                assert r[key] == check.digest(publication / file), (sample.name, arch, key)


def capture(root, arch, runner=subprocess.run):
    source = identity()
    assert platform.system() == "Linux" and platform.machine() == arch
    assert arch in {"x86_64", "aarch64"}
    root = external(root)
    if arch == "x86_64":
        root.mkdir(parents=True, exist_ok=False)
        (root / "samples").mkdir()
    else:
        # Never accept a marker in place of independently checking all bytes.
        assert (root / "capture-complete-x86_64.json").is_file()
        verify_samples(root, ["x86_64"], source)
        assert not (root / "ledger-aarch64.jsonl").exists()
    for index in range(1, SAMPLES + 1):
        sample = root / "samples" / f"{index:02}"
        if arch == "x86_64":
            sample.mkdir()
        publication = sample / "publication"
        runtime = sample / f"r3-runtime-{arch}"
        if arch == "x86_64":
            env = os.environ.copy()
            env["COGLET_R3_PUBLICATION_DIR"] = str(publication)
            invoke(root, arch, index, ["--publication"], env, runner, publication / "manifest.json")
        invoke(root, arch, index, ["--runtime"], runtime_env(publication, runtime), runner, runtime / "manifest.json")
    arches = ["x86_64"] if arch == "x86_64" else ["x86_64", "aarch64"]
    verify_samples(root, arches, source)
    complete(root / f"capture-complete-{arch}.json", source)
    if arch == "aarch64":
        pairs = root / "pairs"
        pairs.mkdir(exist_ok=False)
        for index, sample in enumerate(sample_dirs(root), 1):
            pair = pairs / sample.name
            pair.mkdir()
            for leg in arches:
                shutil.copytree(sample / f"r3-runtime-{leg}", pair / leg)
            invoke(root, arch, index, ["--aggregate", str(pair)], runtime_env(sample / "publication", pair), runner)
        complete(root / "aggregate-complete.json", source)
    print(f"{arch}: {SAMPLES} complete R3 recurrence samples; NOT root-cause proof, NOT Stage2PASS", flush=True)


if __name__ == "__main__":
    if len(sys.argv) != 3 or sys.argv[1] not in {"--x86", "--arm"}:
        raise SystemExit("use --x86 FRESH_EXTERNAL_DIR or --arm DOWNLOADED_X86_DIR")
    capture(Path(sys.argv[2]), "x86_64" if sys.argv[1] == "--x86" else "aarch64")

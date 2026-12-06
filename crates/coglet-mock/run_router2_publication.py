#!/usr/bin/env python3
"""Run the protected deployment/publication lane (a required part of the full router2 gate).

Requires real protected CI acquisition and native WAMR; never falls back to dev
CI fixtures or SKIP. `run_router2_conformance.py` invokes `run()` and exits 0 only
when this lane passes on both backends alongside the hub2 suite.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parents[2]
HERE = Path(__file__).resolve().parent
CASES = ("protected-initial-deploy", "protected-source-substitution",
         "protected-output-pin-substitution", "protected-rewrite-failure", "protected-gate-failure")


def verify_report(report):
    cases = ET.parse(report).findall(".//testcase")
    expected = {(f"router2-{backend}.hub2-publication", case)
                for backend in ("reference", "mock") for case in CASES}
    found = [(c.get("classname"), c.get("name")) for c in cases]
    if len(found) != len(expected) or set(found) != expected:
        raise ValueError(f"missing/duplicate protected publication cases: {found}")
    if any(c.find(tag) is not None for c in cases for tag in ("failure", "error", "skipped")):
        raise ValueError("protected publication fixture/oracle failure")
    return len(cases)


def run(evidence_dir):
    """Run the protected lane into a fresh directory; return the verified case count."""
    out = Path(evidence_dir).resolve()
    out.mkdir(parents=True, exist_ok=False)
    env = {**os.environ, "CARGO_INCREMENTAL": "0", "CARGO_PROFILE_DEV_DEBUG": "0",
           "CARGO_PROFILE_TEST_DEBUG": "0"}
    with (out / "transform-build.log").open("wb") as log:
        subprocess.run(["cargo", "build", "--locked", "-p", "coglet-transform", "--bins"],
                       cwd=ROOT, env=env, stdout=log, stderr=subprocess.STDOUT, check=True)
    messages = out / "build-messages.jsonl"
    with messages.open("wb") as log, (out / "build.log").open("wb") as errors:
        subprocess.run(["cargo", "test", "--locked", "-p", "coglet-hub", "--features",
                        "r3-qualification", "--test", "router2_installed", "--no-run",
                        "--message-format=json"], cwd=ROOT, env=env, stdout=log,
                       stderr=errors, check=True)
    selected = [m["executable"] for line in messages.read_text().splitlines()
                if (m := json.loads(line)).get("reason") == "compiler-artifact"
                and m["target"]["name"] == "router2_installed" and m.get("executable")]
    if len(selected) != 1:
        raise ValueError(f"missing/ambiguous actual fixture executable: {selected}")
    env["COGLET_ROUTER2_INSTALLED_EXE"] = str(Path(selected[0]).resolve())
    env["COGLET_ROUTER2_PUBLICATION_DIR"] = str(out / "publication")
    junit = out / "publication.xml"
    with (out / "wire.log").open("wb") as log:
        subprocess.run([str(ROOT / "conformance/run"), "--registry",
                        str(HERE / "router2-publication.toml"), "--junit", str(junit)],
                       cwd=ROOT, env=env, stdout=log, stderr=subprocess.STDOUT, check=True)
    count = verify_report(junit)
    from router2_publication_replay_oracle import verify
    oracles = {backend: verify(out / "publication" / backend)
               for backend in ("reference", "mock")}
    (out / "independent-replay-oracles.json").write_text(json.dumps(oracles, indent=2) + "\n")
    from router2_publication_device_oracle import verify as verify_device
    device_oracles = {backend: verify_device(out / "publication" / backend)
                      for backend in ("reference", "mock")}
    (out / "independent-device-oracles.json").write_text(json.dumps(device_oracles, indent=2) + "\n")
    print(f"Protected deployment and refusal lane: {count} exact dual-listener cases PASS; zero skips.")
    return count


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--evidence-dir", type=Path, required=True,
                        help="fresh directory for real public publications, raw logs and JUnit")
    args = parser.parse_args()
    run(args.evidence_dir)
    print("Standalone lane run; the full gate is run_router2_conformance.py, which also requires this lane.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

#!/usr/bin/env python3
"""Run the unchanged frozen hub event kernel subset, with zero skips allowed."""
from collections import Counter
from pathlib import Path
import os
import subprocess
import tempfile
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parents[2]
HERE = Path(__file__).resolve().parent
CASES = (
    "event-batch-dedup", "event-coglet-forged-event", "event-empty-probe",
    "event-foreign-coglet", "event-gap", "event-offset-conflict",
    "event-retry-a-after-b", "event-runtime-wake", "event-source-gap",
    "event-source-repeat",
)


def validate_report(report):
    cases = ET.parse(report).findall('.//testcase')
    expected = Counter(('coglet-hub-event-kernel-real-iroh.hub', name) for name in CASES)
    actual = Counter((c.get('classname'), c.get('name')) for c in cases)
    if actual != expected or any(
            c.find(tag) is not None for c in cases for tag in ('skipped', 'failure', 'error')):
        raise RuntimeError('incomplete kernel subset; exact identities and zero skips/errors required')
    return len(cases)


if __name__ == "__main__":
    report = ROOT / "target/hub-kernel-conformance.xml"
    report.unlink(missing_ok=True)  # A failed current launch must not expose stale proof.
    subprocess.run(["cargo", "build", "--locked", "-j", "2", "-p", "coglet-hub", "--example", "conformance_peer"], cwd=ROOT, check=True)
    with tempfile.TemporaryDirectory(prefix="coglet-hub-conformance-", dir=os.environ.get("TMPDIR", ROOT / "target")) as state:
        suite = Path(state) / "hub"
        suite.mkdir()
        for case in CASES:
            # Symlink the exact original bytes. No fixture rewriting or alternative cases.
            (suite / f"{case}.json").symlink_to(ROOT / f"conformance/hub2/{case}.json")
        subprocess.run([str(ROOT / "conformance/run"), "--registry", str(HERE / "conformance.toml"), "--cases", state, "--junit", str(report)], cwd=ROOT, check=True)
    count = validate_report(report)
    print(f"Kernel subset: {count} unchanged hub cases passed; zero skipped. Full hub conformance is not claimed.")

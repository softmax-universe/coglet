#!/usr/bin/env python3
"""Router 2.0 integration gate. Partial progress is INCOMPLETE, never success."""
from pathlib import Path
import argparse
import json
import os
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parents[2]
HERE = Path(__file__).resolve().parent
BACKENDS = ("router2-reference", "router2-mock")
ORIGINAL = json.loads((HERE / "router2-original-cases.json").read_text())
PUBLICATION_LANE = "hub2-publication"
PUBLICATION_GROUP = "signed-patch-build-provenance-replay"
PUBLICATION_LEGACY = frozenset((
    "git-push-activate", "publish-rewrite-failure-no-promotion",
    "publish-rewrite-record-and-replay", "publish-rewrite-substitution-rejected",
))
ADDITIONAL_ACCEPTANCE = frozenset((
    "all-method-positive-relay-and-exact-grants", "original-actor-ticket-receipt-reopen",
    "queued-revocation-and-crash-atomicity", "saturated-stream-control-fairness",
    "signed-patch-build-provenance-replay", "removed-method-and-version-refusal",
))


def verify_report(report, expected):
    """Require the exact backend/case product, including duplicate detection."""
    cases = ET.parse(report).findall(".//testcase")
    wanted = {(backend + ".hub2", name) for backend in BACKENDS for name in expected}
    found = [(c.get("classname"), c.get("name")) for c in cases]
    if len(found) != len(wanted) or set(found) != wanted:
        raise ValueError(f"incomplete/duplicate router2 report: wanted {sorted(wanted)}, got {found}")
    if any(c.find(tag) is not None for c in cases for tag in ("skipped", "failure", "error")):
        raise ValueError("router2 cases failed or skipped; no qualification")
    return len(cases)


def publication_lane_cases(data):
    """Protected publication-lane identities referenced by the coverage inventory."""
    refs = []
    for row in data["legacy_cases"].values():
        if row.get("lane") == PUBLICATION_LANE:
            refs += [row["replacement"], *row.get("additional_replacements", [])]
    actual = {p.stem for p in (ROOT / "conformance" / PUBLICATION_LANE).glob("*.json")}
    # Publication identities are shared by several original groups, so duplicates are
    # allowed here only; every one must exist and every actual case must be referenced.
    groups = data["additional_implemented"]
    if not isinstance(groups, dict) or any(not isinstance(v, list) for v in groups.values()):
        raise ValueError("additional_implemented must map groups to case lists")
    group = groups.get(PUBLICATION_GROUP)
    if not group or not set(group) <= actual:
        raise ValueError(f"{PUBLICATION_GROUP} must be non-empty and map only to publication-lane cases")
    for name, row in data["legacy_cases"].items():
        in_lane = row.get("replacement") in actual or name in PUBLICATION_LEGACY
        if in_lane and (row.get("status") != "implemented" or row.get("lane") != PUBLICATION_LANE
                        or row.get("replacement") not in actual
                        or not set(row.get("additional_replacements", [])) <= actual):
            raise ValueError(f"legacy case {name} must be implemented in the {PUBLICATION_LANE} lane")
    publication = {n for names in groups.values() for n in names if n in actual}
    publication |= set(refs)
    if not publication or publication != actual or not set(refs) <= actual:
        raise ValueError("publication-lane inventory does not match conformance/hub2-publication")
    return sorted(publication)


def inventory():
    data = json.loads((HERE / "router2-coverage.json").read_text())
    publication = set(publication_lane_cases(data))
    entries = data["legacy_cases"]
    # Preserve the original sixty acceptance identities across ADR-0031's
    # canonical renames and immutable archival moves; no coverage is dropped.
    original_names = {
        "manage-inbox-protected": "debug-inbox-protected",
        "manage-traversal": "debug-traversal",
    }
    original = ORIGINAL
    current = [p for p in (ROOT / "conformance/hub2").glob("*.json")
               if p.stem in original["original_cases"]]
    if len(set(current)) != 44:
        raise ValueError("legacy acceptance inventory drift")
    archived = list((ROOT / "conformance/fixtures/hub0/conformance").glob("*.json"))
    legacy = {original_names.get(p.stem, p.stem) for p in current}
    legacy |= {p.stem for p in archived}
    if set(entries) != legacy or len(entries) != 60 or len(current) + len(archived) != 60:
        raise ValueError("legacy acceptance inventory drift")
    if data["protocol"] != "2.0":
        raise ValueError("router2 gate requires protocol 2.0")
    for name, row in entries.items():
        if row.get("status") not in ("implemented", "pending"):
            raise ValueError(f"invalid acceptance status for {name}")
        if row["status"] == "implemented" and (not isinstance(row.get("replacement"), str) or not row["replacement"]):
            raise ValueError(f"invalid implemented replacement for {name}")
    additional = data["additional_pending"]
    if (not isinstance(additional, list) or any(not isinstance(n, str) or not n for n in additional)
            or len(additional) != len(set(additional)) or set(additional) & set(entries)):
        raise ValueError("additional acceptance groups must have unique distinct identities")
    implemented = data.get("additional_implemented", {})
    if (not isinstance(implemented, dict) or set(implemented) & set(additional)
            or set(implemented) | set(additional) != ADDITIONAL_ACCEPTANCE):
        raise ValueError("additional acceptance inventory drift")
    group_cases = []
    for group, cases in implemented.items():
        cases = [n for n in cases if n not in publication] if isinstance(cases, list) else cases
        if (not isinstance(cases, list) or any(not isinstance(n, str) or not n for n in cases)):
            raise ValueError(f"invalid implemented additional group {group}")
        if not cases and group != PUBLICATION_GROUP:
            raise ValueError(f"empty implemented additional group {group}")
        group_cases.extend(cases)
    replacements = [row["replacement"] for row in entries.values()
                    if row["status"] == "implemented" and row["replacement"] not in publication]
    supplemental = data.get("supplemental_cases", [])
    if not isinstance(supplemental, list) or any(not isinstance(n, str) or not n for n in supplemental):
        raise ValueError("invalid supplemental acceptance identities")
    all_active = replacements + supplemental + group_cases
    if len(set(all_active)) != len(all_active) or set(all_active) & set(additional):
        raise ValueError("duplicate/overlapping acceptance replacement identities")
    active = set(all_active)
    actual = {p.stem for p in (ROOT / "conformance/hub2").glob("*.json")}
    isolated = set(original["isolated_cases"])
    if len(isolated) != 26 or not isolated <= set(original["original_cases"]) or active & isolated:
        raise ValueError("isolated receiver/publication inventory drift")
    if active | isolated != actual:
        raise ValueError("implemented case inventory does not match the actual hub2 suite")
    pending = [name for name, row in entries.items() if row["status"] != "implemented"]
    pending += data["additional_pending"]
    return sorted(active), sorted(pending)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--no-build", action="store_true", help="reuse wire peers; Cargo still pins the lifecycle test executable")
    parser.add_argument("--junit", type=Path, default=ROOT / "target/router2-conformance.xml")
    parser.add_argument("--publication-evidence-dir", type=Path, default=None,
                        help="fresh directory for the protected publication lane (must not exist; default: new temp dir)")
    parser.add_argument("--no-publication", action="store_true",
                        help="skip the protected publication lane; the gate is then INCOMPLETE, never success")
    args = parser.parse_args()
    expected, pending = inventory()
    publication = publication_lane_cases(json.loads((HERE / "router2-coverage.json").read_text()))
    env = {**os.environ, "CARGO_INCREMENTAL": "0", "CARGO_PROFILE_DEV_DEBUG": "0", "CARGO_PROFILE_TEST_DEBUG": "0"}
    if not args.no_build:
        subprocess.run(["cargo", "build", "--locked", "-j", "2", "-p", "coglet-mock", "-p", "coglet-runtime", "--features", "coglet-mock/test-controls", "--example", "router2_conformance_peer", "--example", "router2_refusal_peer", "--example", "router2_saturation_peer"], cwd=ROOT, env=env, check=True)
        # Build and R3-qualify the real counter unless an external artifact is supplied.
        if "COGLET_COUNTER_WASM" not in env:
            subprocess.run(["bash", "sdk/guest-rust/build-guests.sh"], cwd=ROOT, env=env, check=True)
        # One binary includes device-only and native modes; WAMR remains opt-in.
        subprocess.run(["cargo", "build", "--locked", "-j", "2", "-p", "coglet-runtime", "--features", "native-engine", "--example", "router2_peer"], cwd=ROOT, env=env, check=True)
        # DEV-only integer-WAT lifecycle bridge uses the real local-1 Service,
        # Builder, native DeviceHandler and independent original SQL/WAL oracle.
    # Do not choose a lifecycle binary by mtime/name or an inherited override.
    # Even --no-build asks Cargo to validate the current checkout's freshness.
    artifact = subprocess.run(["cargo", "test", "--locked", "-j", "2", "-p", "coglet-hub", "--features", "optimizer-operator", "--test", "promotion", "--no-run", "--message-format=json"], cwd=ROOT, env=env, check=True, stdout=subprocess.PIPE, text=True)
    paths = []
    for line in artifact.stdout.splitlines():
        message = json.loads(line)
        if (message.get("reason") == "compiler-artifact"
                and message.get("target", {}).get("name") == "promotion"
                and message.get("executable")):
            paths.append(message["executable"])
    if len(paths) != 1 or not Path(paths[0]).is_file():
        raise ValueError("Cargo did not identify exactly one lifecycle test executable")
    env["COGLET_ROUTER2_INSTALLED_EXE"] = str(Path(paths[0]).resolve())
    counter = Path(os.environ.get("COGLET_COUNTER_WASM", ROOT / "target/guests/wasm32-wasip1/release/coglet_counter.wasm"))
    if not counter.is_file():
        raise SystemExit(f"qualified coglet-counter wasm missing ({counter}); run sdk/guest-rust/build-guests.sh or set COGLET_COUNTER_WASM")
    # Isolated receiver inputs share storage, not this backend's fixture contract.
    with tempfile.TemporaryDirectory(prefix="router2-cases-") as directory:
        suite = Path(directory) / "hub2"
        suite.mkdir()
        for name in expected:
            (suite / f"{name}.json").symlink_to(ROOT / "conformance/hub2" / f"{name}.json")
        subprocess.run([str(ROOT / "conformance/run"), "--registry", str(HERE / "router2-conformance.toml"), "--cases", directory, "--junit", str(args.junit)], cwd=ROOT, env=env, check=True)
    count = verify_report(args.junit, expected)
    print(f"Router 2.0 implemented subset: {count} exact backend/case identities passed; zero skips.", flush=True)
    if args.no_publication:
        pending = pending + [f"{PUBLICATION_LANE} (not run)"]
    else:
        # Real protected CI acquisition, signed patch install and provenance replay on both backends.
        sys.path.insert(0, str(HERE))
        import run_router2_publication as lane
        if sorted(lane.CASES) != publication:
            raise ValueError("publication runner cases drifted from the coverage inventory")
        evidence = args.publication_evidence_dir or Path(tempfile.mkdtemp(prefix="router2-publication-")) / "evidence"
        pub_count = lane.run(evidence)
        print(f"Router 2.0 protected publication lane: {pub_count} exact backend/case identities passed; zero skips.", flush=True)
    if pending:
        print(f"INCOMPLETE: {len(pending)} legacy migrations/additional acceptance groups remain: " + ", ".join(pending), flush=True)
        return 2
    print("Router 2.0 full acceptance passed on both backends.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
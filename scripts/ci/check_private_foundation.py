#!/usr/bin/env python3
"""Execute the default-off ADR-0038 foundation libraries without skips.

This is incremental component/receiver regression coverage, NOT H-private
qualification: the seven ADR acceptance cases and paired reference/mock wire
proof remain outstanding. Production feature defaults are unchanged.
"""
from pathlib import Path
import json
import os
import re
import subprocess

ROOT = Path(__file__).resolve().parents[2]
REQUIRED = {
    "coglet-runtime": {
        "execution::private_admission_tests::private_derived_files_owner_only_exact_committed_output_and_restart",
        "execution::private_admission_tests::private_derived_files_unclassified_boundary_is_sticky_after_consumption",
        "execution::private_admission_tests::private_step_code_cut_numeric_collision_refuses_retained_exports",
        "device::private_publication_tests::derived_file_read_owner_positive_and_held_revision_negative",
        "device::private_publication_tests::prepare_resets_held_derived_file_stream_before_ack",
        "device::private_publication_tests::fin_await_authorized_survives_revalidation",
    },
    "coglet-hub": {
        "kernel::private_ownership_tests::ownership_upgrade_withholds_unclassified_legacy_private_payloads",
        "kernel::private_ownership_tests::ownership_pending_transfer_blocks_participant_and_source_registration",
    },
}


def inventory(output, required):
    names = re.findall(r"^(.+): test$", output, re.MULTILINE)
    if not names or len(names) != len(set(names)) or not required <= set(names):
        raise ValueError("missing, duplicate or zero foundation inventory")
    return set(names)


def validate_run(output, names):
    outcomes = re.findall(r"^test (\S+) \.\.\. (\S+)$", output, re.MULTILINE)
    summaries = re.findall(
        r"^test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured; (\d+) filtered out;",
        output, re.MULTILINE,
    )
    if (len(outcomes) != len(names) or {n for n, _ in outcomes} != names
            or any(status != "ok" for _, status in outcomes)
            or summaries != [(str(len(names)), "0", "0", "0", "0")]):
        raise ValueError("foundation execution missing, duplicated, filtered, skipped or failed")


def main():
    evidence = Path(os.environ.get("COGLET_PRIVATE_FOUNDATION_EVIDENCE", ROOT / "target/private-foundation"))
    evidence.mkdir(parents=True, exist_ok=True)
    env = dict(os.environ, CARGO_INCREMENTAL="0", CARGO_PROFILE_DEV_DEBUG="0", CARGO_PROFILE_TEST_DEBUG="0")

    def run(label, args):
        print("+ " + " ".join(args), flush=True)
        result = subprocess.run(args, cwd=ROOT, env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        (evidence / f"{label}.log").write_text(result.stdout)
        print(result.stdout, end="", flush=True)
        result.check_returncode()
        return result.stdout

    # Hub builder fixtures resolve these sibling executables, even for --lib.
    run("tools", ["cargo", "build", "--locked", "-p", "coglet-transform", "--bins"])
    run("clippy", ["cargo", "clippy", "--locked", "-p", "coglet-runtime", "-p", "coglet-proto", "-p", "coglet-hub",
                   "--all-targets", "--features", "coglet-runtime/private-ownership-foundation,coglet-hub/private-ownership-foundation",
                   "--", "-D", "warnings"])
    counts = {}
    for package, required in REQUIRED.items():
        base = ["cargo", "test", "--locked", "-p", package, "--features", "private-ownership-foundation", "--lib"]
        names = inventory(run(package + ".list", base + ["--", "--list"]), required)
        # Never use quarantine/filter helpers for this foundation inventory.
        validate_run(run(package + ".test", base + ["--", "--test-threads=4"]), names)
        counts[package] = len(names)
    head = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    dirty = bool(subprocess.check_output(["git", "status", "--porcelain", "--untracked-files=no"], cwd=ROOT, text=True))
    if os.environ.get("GITHUB_ACTIONS") == "true" and dirty:
        raise ValueError("foundation CI source changed during execution")
    manifest = {"head": head, "dirty": dirty, "counts": counts, "qualification": "foundation-only; H-private withheld"}
    (evidence / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    print(json.dumps(manifest), flush=True)


if __name__ == "__main__":
    main()

#!/usr/bin/env python3
"""Reproduce bounded run89f04e07 observations, never acoustic acceptance."""
import collections
import hashlib
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parent / "run89f04e07"


def rows(path):
    return [json.loads(line) for line in path.read_text().splitlines()]


def main():
    manifest = json.loads((ROOT / "sha256.json").read_text())
    for name, expected in manifest.items():
        assert hashlib.sha256((ROOT / name).read_bytes()).hexdigest() == expected, name
    lifecycle = rows(ROOT / "reused-host-run89f04e07/lifecycle.jsonl")
    observed = [r for r in lifecycle if r.get("status") == "observed"]
    assert len(observed) == 200
    assert [r["index"] for r in observed] == list(range(200))
    assert lifecycle[-1]["status"] == "diagnostic-complete"
    result = {
        "not_acoustic_acceptance": True,
        "verified_manifest_files": len(manifest),
        "soundless": {
            "terminal": lifecycle[-1],
            "minimum_captured_frames": min(r["progress"]["captured_frames"] for r in observed),
            "maximum_host_observed_drain_gap_ms": max(r["progress"]["max_drain_gap_ms"] for r in observed),
        },
        "routes": {},
    }
    for mode, directory in [("reused", "route-observer-run89f04e07"), ("fresh", "route-observer-fresh-run89f04e07")]:
        samples = rows(ROOT / directory / "process-routes.jsonl")
        active = [r for r in samples if r["running_output"] == [0, 1]]
        assert active
        result["routes"][mode] = {
            "total_samples": len(samples),
            "active_output_samples": len(active),
            "output_device_lists": sorted({tuple(r["output_devices"][1]) for r in active}),
            "input_device_lists": sorted({tuple(r["input_devices"][1]) for r in active}),
            "requested_lg_output_id_in_this_inventory": 79,
        }
    # Phase wall_time is rounded to seconds. The interior interval below
    # excludes the entire uncertain second at the noise/tones boundary.
    from datetime import datetime, timedelta
    calibration_dir = ROOT / "route-observer-calibration-run89f04e07"
    progress = rows(calibration_dir / "diagnostic/capture-progress.jsonl")
    phase_ends = {r["phase"]: datetime.fromisoformat(r["wall_time"].replace("Z", "+00:00")) for r in progress}
    samples = rows(calibration_dir / "process-routes.jsonl")
    interior = [r for r in samples if phase_ends["calibration-noise"] + timedelta(seconds=1) <= datetime.fromisoformat(r["time"]) < phase_ends["calibration-tones"] and r["running_output"] == [0, 1]]
    assert interior
    result["calibration_route"] = {
        "total_samples": len(samples),
        "tone_phase_interior_active_samples": len(interior),
        "tone_phase_output_device_lists": sorted({tuple(r["output_devices"][1]) for r in interior}),
        "active_output_list_counts": dict(collections.Counter(str(r["output_devices"][1]) for r in samples if r["running_output"] == [0, 1])),
        "guard": json.loads((calibration_dir / "guard-result.json").read_text()),
    }
    trial_rows = rows(ROOT / "stability-run89f04e07/runs.jsonl")
    inventory = dict(collections.Counter(r["kind"] for r in trial_rows))
    assert inventory == {"ringdown": 5, "barge": 4, "duck": 2}
    calibration = json.loads((ROOT / "stability-run89f04e07/session.json").read_text())["calibration"]
    result["stability"] = {
        "inventory": inventory,
        "calibration_1400_p10": calibration["tone_1400_p10"],
        "barge_nonexact": [{k: r[k] for k in ("index", "offset_ms", "credited_words", "acoustic_full_words", "word_fractions")} for r in trial_rows if r["kind"] == "barge" and not r["word_exact"]],
        "duck_late_ratios": [r["duck_late_level_ratio"] for r in trial_rows if r["kind"] == "duck"],
    }
    polls = rows(ROOT / "stability-run89f04e07/volume-guard.jsonl")
    armed = [r for r in polls if r.get("event") == "poll" and r.get("armed")]
    result["stability"]["armed_default_output_volume_polls"] = len(armed)
    result["stability"]["armed_default_output_volume_values"] = sorted({r["volume"] for r in armed})
    result["stability"]["restored_default_output_volume"] = polls[-1]["volume"]
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()

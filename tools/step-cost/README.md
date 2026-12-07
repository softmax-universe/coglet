# Offline runtime step-cost report

Python standard library only. Run from the repository root:

```sh
python3 tools/step-cost/report.py INPUT.jsonl --json --expected-steps 100
python3 tools/step-cost/report.py INPUT.jsonl --expected-steps 100
python3 -m unittest discover -s tools/step-cost -p test_report.py -v
```

The reporter opens the UTF-8 JSONL input read-only. It validates every row before
printing anything; invalid input exits nonzero on stderr with no partial report.
Blank rows, duplicate JSON keys, NaN/Infinity, malformed JSON, invalid hashes,
missing fields, bool-as-number, negative or fractional durations, unsupported
version/configuration/outcome, mixed provenance and duplicate/gapped/out-of-order
indices are refused. Indices start at zero, including warmup samples. Required
fields follow the frozen v1 contract; additional fields do not affect the report.
A state hash accepts hexadecimal SHA256; source commits require 40 lowercase hex
characters. All provenance is checked on warmup rows too.

JSON output contains `provenance` (schema version, run ID, source commit, host,
engine, workload, coglets and rate), `warmup_count`, `measured_count`, `step_ns`
and `event_to_effect_ns` (each with `p50`, `p99`, `max`), and `missed_slots`.
Durations remain integer nanoseconds. Quantiles and missed slots include only
measured samples, never warmup. Nearest-rank sorts n measurements and selects
`ceil(p*n)-1` (zero-based) for p=0.5 and p=0.99, without interpolation. For 1..100,
p50=50, p99=99, max=100. A one-element sequence returns that element for all three.

`--expected-steps N` requires at least N measured samples, excluding warmup; N
must be positive. Without it, nonempty partial runs can be summarized, but are
not thereby complete. A valid JSON prefix truncated between complete rows cannot
be distinguished from a shorter run without this option. Empty and warmup-only
runs always fail. The reporter validates recorded claims; it cannot authenticate
producer custody, successful replay or the identity of the host/commit.

`step_ns` measures admission through durable commit and local effect recording.
`event_to_effect_ns` includes scheduling delay from planned input arrival; their
start boundaries are not equal. Phase durations are validated but not invented,
summed or used to infer a breakdown; an empty `phases_ns` is allowed. Timings
are host observations, not replay inputs. No voice, JavaScript, concurrency,
other-host or other-engine performance inference is supported.

## Real producer integration (after slice 1 lands)

The fixture tests contain invented timings for validation only, not performance
evidence. Once the native example is on main, use a fresh scratch output location:

```sh
OUT="$(mktemp -d)/samples.jsonl"
cargo run --locked -p coglet-runtime --features native-engine --example step_cost_probe -- --out "$OUT" --warmup 20 --steps 100 --rate-hz 10
python3 tools/step-cost/report.py "$OUT" --json --expected-steps 100
```

The producer is bounded to 120 seconds after build and uses isolated fixture
storage, not production handles. A failed producer invocation is not a successful
benchmark; retain its failure rather than replacing samples. Preserve original
raw JSONL plus stdout/stderr and attach the raw samples and report to the PR/card,
not in trailing source commits. Final acceptance requires the real producer run
and replay evidence as well as the merged reporter PR. See the
[frozen phase-1 contract](../../docs/specs/active/2026-12-07-measure-first-runtime-step-cost.md).

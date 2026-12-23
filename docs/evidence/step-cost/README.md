# Native step-cost evidence (phase 1)

This directory records real observations only. The requested 10/60/120 Hz
qualification is not complete, and no class budget verdict or snapshot-start
implementation is justified by the phase-1 probe alone.

## Contract boundary

The [spec](../../specs/implemented/2026-12-07-measure-first-runtime-step-cost.md)
freezes schema v1 to one synthetic stateful WAMR guest, one coglet, 10 Hz,
20 warmup and 100 measured steps. It explicitly excludes Face/JS qualification,
concurrency sweeps and Wasmtime parity. Internal phase timings are unavailable
through the existing public APIs (`phases_ns` is empty).

At source commit `ab3628c3`:

- `crates/coglet-runtime/examples/step_cost_support/mod.rs:38-42` rejects any
  `--rate-hz` other than `10`; `PERIOD` is fixed to 100 ms at lines 15-16,
  and the emitted `rate_hz` is hard-coded to 10 at line 245.
- `tools/offline/step.py` rejects any sample with `rate_hz != 10`.
- The active spec's frozen JSONL contract requires `rate_hz=10` and says neither
  builder changes it unilaterally. Its acceptance scope explicitly forbids
  extrapolating to voice/JS/concurrency.

Changing a JSON field or passing an unsupported flag cannot establish paced
60/120 Hz evidence. Those runs require an approved extension of the producer,
validator and frozen contract, outside this evidence-only card's touch set.
Voice/Face and interpreted-language budgets also require their actual workloads
and an explicit budget definition; there are no frozen numerical budgets for
these classes in the active spec. A synthetic 10 Hz result must not close
[the idea](../../ideas/per-step-cost-and-snapshot-start.md) as weak-evidence.

## Local checks

On Linux x86_64 host `hermes-worker-a2`, rustc 1.100.0, cargo 1.100.0:

- `python3 scripts/check_structure.py`: 0 findings.
- `python3 -B -m unittest tools.offline.tests.test_step -v`: 14 tests pass.

- `cargo test --locked -p coglet-runtime --features native-engine --lib`:
  534 passed, 0 failed, 7 ignored (356.67 s).
- `cargo test --locked -p coglet-runtime --features native-engine --example step_cost_probe`:
  3 tests pass, including `config_refuses_non_phase_one_and_ambiguous_options`.
- Native smoke: 20 warmup + 100 measured, 120 effects checked; durable reopen
  and fresh WAMR replay pass. Both 60 and 120 Hz invocations exit 1 with
  `step_cost_probe: phase 1 requires --rate-hz 10`; neither produces samples.

## Observed 10 Hz run (2026-12-14 UTC)

[Raw JSONL](linux-worker-a2-10hz.jsonl) is copied unchanged from the native
probe; [report JSON](linux-worker-a2-10hz.report.json) is stdout from:

```sh
python3 -B -m tools.offline cost step docs/evidence/step-cost/linux-worker-a2-10hz.jsonl --json --expected-steps 100
```

Full source commit: `ab3628c39a7e69ae139e34f42d42d152fcd016d1`.
Invocation: the spec's smoke command with `--warmup 20 --steps 100 --rate-hz 10`.
This is the default dev profile, not a release-profile benchmark. A crate test
build was active during preparation; the host was not reserved or characterized
for isolation. These are observations of this run, not a calibrated capacity
claim. No internal breakdown or CPU-per-coglet data is available.

| Metric | p50 (ns) | p99 (ns) | max (ns) |
| --- | ---: | ---: | ---: |
| step | 118643904 | 607800961 | 690079271 |
| event-to-effect | 1522385308 | 6325355051 | 6340718735 |

Measured missed slots: **98 / 100**. Even this synthetic workload misses the
100 ms input-slot envelope in this run. This is not proof that Face or JS miss
a class-specific budget; those workloads were not executed. It does not justify
snapshot start or identify instantiation as the dominant cost.

Raw SHA256: `e311f352d38d19260ef3960f772321d0c7e423d1057bbf5bc72a49cd864a8744`.
Report SHA256: `ade84cec02cd36ab4791b88c01b19e73d9de43158a28c786819462ec5f9aeaa0`.

## Release-profile runs (2026-12-23 UTC)

Six [release-profile runs](release-2026-12-23/README.md) at source commit
`6828418830fcc43157a4990fb729359a7386b176`, three on each of two unreserved
container hosts, all passed the effect and replay checks and missed 0/100
slots. Step p50 was 31.958 to 34.633 ms, p99 37.973 to 44.861 ms and max
48.677 ms or less. The synthetic 10 Hz miss above did not recur. The runs do
not isolate why, and they do not qualify any other rate or workload.

Step time rose with step index in all six runs (median 26.9 to 28.5 ms over
measured samples 1-25, 36.6 to 40.0 ms over samples 76-100). These figures apply
only to a 120-step history; longer-run behavior is unmeasured and the cause was
not isolated.

## History-length runs (2026-12-23 UTC)

[Three 1,200-step runs](history-2026-12-23/README.md) of a separate probe at
source commit `e0052bd12ec2ba7104a23b7b6a069ebb72000fa6` show step time still
growing with history, apart from one drop near step 722 where the WAL switches
to state deltas. Guest execution stayed flat; the growth is in host-side work.
The frozen phase-1 contract is unchanged.

## Bounded evidence disposition

The 2026-12-14 bounded-work ruling on evidence card
`t_911b069d73f14e74` keeps the frozen 10 Hz contract. This evidence PR
preserves the validated observation only; 60/120 Hz and undefined per-class
budget qualification are deferred, without changing the original acceptance
criteria. The idea and #373 remain open.

Required invariant: do not mark unexecuted acceptance criteria complete or
fabricate 60/120 Hz results. Any future rate or workload qualification needs
an explicit contract and budget definition before measurement. ADR-needed:
if those measurements establish a class-budget miss, design snapshot start
separately; no ABI/package/runtime optimization is part of this evidence.

---
status: in-progress
priority: high
issue: 373
source: coglet ADR 0001
created: 2026-12-04
---

# Measure Real Per-Step Cost; Snapshot Start If It Misses the Budget

- **Tracking issue:** [#373](https://github.com/softmax-universe/coglet/issues/373)
- **Reference:** [ADR 0001](../adr/0001-engine-findings-cap.md) (fresh-instance latency), [coglets and runtime](../cogent-design/coglets-and-runtime.md) (step loop, filesystem as state)

## Problem / Motivation

Every step runs on a fresh Wasm instance, with state in files. That gives exact replay, clean crash recovery, patching between steps and idle coglets that cost nothing. The open question is what it costs for workloads the existing measurement does not cover.

ADR 0001 measured about 75 µs p50 and 122 µs p99 per fresh wake, and zero missed slots at 10 Hz. The guest was a 200 KB Rust module with no imports and no file access. The ADR says the result promises nothing for a real Face workload, many concurrent coglets, filesystem tree snapshots, event decoding or journaling.

Two workloads now in view fall outside it:

- **Interpreted-language guests.** A coglet's policy can be in any language the runtime has an engine for. Today that means bundling a script with an interpreter into a Wasm guest (for example JavaScript with QuickJS). Such a guest boots the interpreter and loads its code on every step. Browser and editor skill policies are examples of workloads to measure at many concurrent instances and a few steps a second each.
- **Continuous input.** Voice is fine as specified: the speech adapter owns the audio and the coglet wakes on start, partial, end, position and barge-in. Touch drag and scroll, and anything that must answer inside one display frame, arrive at 60 to 120 events a second. Batching protects throughput but adds latency.

## Proposed Design

**1. Measure first.** A benchmark under the real runtime (not the engine probe), counting the whole step: admission, instantiation, reading and writing `/data`, state tree hash, journal append, effect dispatch.

| Axis | Values |
| --- | --- |
| Guest | The Rust fast-loop reference coglet; the Face guest on a recorded voice session; a JavaScript skill bundled with an interpreter |
| Event rate | 10, 60 and 120 events a second, paced |
| Concurrency | 1, 100 and 1,000 coglets on one runtime |
| Engines | WAMR interpreter and Wasmtime |
| Reported | Step p50, p99 and max; event-to-effect latency; missed slots; CPU per coglet; a breakdown of where the time goes |

Publish the numbers and set a per-step budget for each class of coglet from them.

**2. If a class misses its budget, snapshot start.** Keep the step semantics exactly as they are: a step is a deterministic function of its event batch and its files, and nothing survives in memory from one step to the next. Change only how the instance comes to exist:

- Run the guest's initialisation once at publication (interpreter created, code loaded and parsed), with no events, no clock and no host calls beyond what admission allows.
- Freeze the resulting linear memory and globals as part of the package, with its hash recorded in provenance beside the code and transform hashes.
- Start each step from a copy-on-write copy of that image and call `step`.

Every step still begins from identical bytes, so replay stays exact and the cost of initialisation is paid once per package, not once per event.

**3. Things the design must settle.**

- Memory admission: the frozen image is the module's initial memory, so it must fit the granted page cap. Never raise the cap to fit.
- The R3 publication transform and compute metering: whether initialisation is metered, and against which budget.
- Start functions, which production admission already has to forbid or bound.
- Whether both engines can instantiate from an image cheaply, and whether the image is engine-neutral or built per engine.
- Cross-engine state-hash comparison still has to hold.

## What Not to Do

- **A long-running guest loop.** It gives up replay, per-step patching and crash recovery, which are the reasons for the architecture.
- **Warm instance reuse as the default.** Keeping an instance alive between steps is faster still, but a guest that quietly keeps state in memory breaks replay until a sampled fresh-instance check catches it. Consider it only if snapshot start is not enough, and only with that check.
- **Moving raw audio or per-frame input into coglets.** High-rate signal stays in adapters, which report events.

## Evidence & Outcome (partial; 2026-12-23)

[Release-profile evidence](../evidence/step-cost/release-2026-12-23/README.md),
source `6828418830fcc43157a4990fb729359a7386b176`: the same synthetic 10 Hz
probe, three runs on each of two unreserved container hosts. All six passed the
effect and replay checks and missed 0/100 slots. Step p50 was 31.958 to
34.633 ms, p99 37.973 to 44.861 ms and max 48.677 ms or less. Internal phase
breakdown is unavailable.

Step time rose with step index in all six runs (median 26.9 to 28.5 ms over
measured samples 1-25, 36.6 to 40.0 ms over samples 76-100), so these figures
apply only to a 120-step history.

[History-length evidence](../evidence/step-cost/history-2026-12-23/README.md),
source `e0052bd12ec2ba7104a23b7b6a069ebb72000fa6`, three 1,200-step runs: step
time grew with history, with one sharp drop at step 722 where the WAL switches to
state deltas. Guest execution stayed at 0.3 to 0.4 ms; the growth is in
host-side enqueue, step and dispatch work, and its cause inside those is not
isolated. Snapshot start targets instance creation, so these numbers give no
reason to expect it to remove this growth.

The earlier 2026-12-14 dev-profile observation follows.

[Native phase-1 evidence](../evidence/step-cost/README.md) from Linux host
`hermes-worker-a2`, source `ab3628c39a7e69ae139e34f42d42d152fcd016d1`:
one synthetic stateful WAMR coglet, 10 Hz, 20 warmup + 100 measured steps;
120 effects checked, durable reopen and fresh WAMR replay passed.
Step p50/p99/max: 118.644 / 607.801 / 690.079 ms.
Event-to-effect p50/p99/max: 1522.385 / 6325.355 / 6340.719 ms;
98/100 measured slots missed. Internal phase breakdown is unavailable.
This default-dev-profile run on an unreserved worker is not a production
capacity measurement and does not isolate instantiation cost.

| Class | Numerical budget | Evidence verdict |
| --- | --- | --- |
| Voice / Face | Not defined by the frozen phase-1 spec | Unqualified: no Face guest or voice trace executed |
| Fast loop | 100 ms at 10 Hz; 16.667 ms at 60 Hz; 8.333 ms at 120 Hz are input-slot envelopes, not approved class p99 budgets | Synthetic 10 Hz release runs missed 0/100 slots (2026-12-23; the 2026-12-14 dev-profile run missed 98/100); actual fast-loop guest and 60/120 Hz are unqualified |
| Interpreted guest | Not defined by the frozen phase-1 spec | Unqualified: no interpreter/JS guest executed |

The producer rejects 60/120 Hz (exit 1), and the frozen v1 validator rejects
`rate_hz != 10`. Extending those requires an explicit spec/scope revision;
relabeling samples would be false evidence. All original acceptance checkboxes
remain open because the full matrix, breakdown and per-class budget definitions
are not established. Do not close #373 or mark this idea `weak-evidence`.
The 2026-12-14 bounded-work ruling on evidence card `t_911b069d73f14e74`
retains the frozen 10 Hz contract and defers 60/120 Hz and undefined budget
qualification; the acceptance criteria below are unchanged.

ADR-needed note: the 2026-12-14 synthetic 10 Hz slot miss did not recur in the
release-profile runs, and nothing here justifies snapshot implementation. If actual class qualification misses its approved
budget, specify snapshot start in an ADR before ABI/package changes. No snapshot
start or warm-instance reuse is implemented here.

## Acceptance Criteria

- [ ] The benchmark runs in CI or on a named host and its results are committed as evidence, with the breakdown.
- [ ] A per-step budget is recorded for at least: voice (Face), a fast loop, and an interpreted-language guest.
- [ ] Either every class meets its budget on fresh instances and this idea is closed as `weak-evidence` with the numbers, or snapshot start is specified in an ADR (it changes the ABI and the package format) and implemented.
- [ ] If implemented: replay of a recorded trace matches every effect and state hash with snapshot start on and off, on both engines.

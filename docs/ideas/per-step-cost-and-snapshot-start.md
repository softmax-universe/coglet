---
status: idea
priority: high
issue: 373
source: softmax-universe/craftmax
created: 2026-12-04
---

# Measure Real Per-Step Cost; Snapshot Start If It Misses the Budget

- **Tracking issue:** [#373](https://github.com/softmax-universe/coglet/issues/373)
- **Reference:** [ADR 0001](../adr/0001-engine-findings-cap.md) (fresh-instance latency), [coglet-runtime.md](../design/coglet-runtime.md) (step loop, filesystem as state), `softmax-universe/craftmax` `docs/design.md` (the AIDE to Wasm coglet transition)

## Problem / Motivation

Every step runs on a fresh Wasm instance, with state in files. That gives exact replay, clean crash recovery, patching between steps and idle coglets that cost nothing. The open question is what it costs for workloads the existing measurement does not cover.

ADR 0001 measured about 75 µs p50 and 122 µs p99 per fresh wake, and zero missed slots at 10 Hz. The guest was a 200 KB Rust module with no imports and no file access. The ADR says the result promises nothing for a real Face workload, many concurrent coglets, filesystem tree snapshots, event decoding or journaling.

Two workloads now in view fall outside it:

- **Interpreted-language guests.** A coglet's policy can be in any language the runtime has an engine for. Today that means bundling a script with an interpreter into a Wasm guest (for example JavaScript with QuickJS). Such a guest boots the interpreter and loads its code on every step. Craftmax plans to move JavaScript Minecraft skills this way, for thousands of helpers at a few steps a second each.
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

## Acceptance Criteria

- [ ] The benchmark runs in CI or on a named host and its results are committed as evidence, with the breakdown.
- [ ] A per-step budget is recorded for at least: voice (Face), a fast loop, and an interpreted-language guest.
- [ ] Either every class meets its budget on fresh instances and this idea is closed as `weak-evidence` with the numbers, or snapshot start is specified in an ADR (it changes the ABI and the package format) and implemented.
- [ ] If implemented: replay of a recorded trace matches every effect and state hash with snapshot start on and off, on both engines.

---
status: shipped
priority: medium
issue: 331
source: softmax-universe/coglet/issues/331
created: 2026-12-02
---

# Speaker / Builder / Wasm-Policy Topology with Declarative Wakes

- **Tracking issue:** [#331](https://github.com/softmax-universe/coglet/issues/331)
- **Reference repos:** `softmax-universe/aide-harness` (`agents.json`, `prompts/`)

## Problem / Motivation

A single monolithic agent struggles to stay responsive in user conversation while simultaneously running long-lived coding/research tasks and fast game/environment control loops. `aide-harness` demonstrates a clean three-role split, while Coglet's Wasm runtime solves the sandboxing gap that `aide-harness`'s `TODO.md` flags for policies and daemons.

## Reference Implementation (`aide-harness`)

- **`agents.json`** declaratively configures:
  - **`speaker`**: sole user-facing agent; fast, conversational, delegates work to `builder`.
  - **`builder`**: concurrent background worker (`runs_at_once: 3`) that creates/updates policies and registers new agents.
  - **`policies`**: fast local programs for real-time loops.
  - **Declarative `wakes`**: event-driven (`coworld.new`, `coworld.updated`) and cron (`0 * * * *`) triggers defined right in the manifest.

## Proposed Design

1. **Reference Cogent Manifest:** Ship a reference multi-coglet manifest separating `speaker` (user-facing), `builder` (concurrent work), `narrator` (diary), and Wasm `policy` coglets (fast, sandboxed, resource-bounded execution).
2. **Declarative Wakes:** Express event-triggered (`world.new`, `world.updated`) and cron-triggered wakes declaratively in the cogent manifest so the router schedules them uniformly with explicit capability grants.
3. **Local Adapter Testbed:** Validate the topology end-to-end against a local browser/editor adapter fixture and recorded event traces.

## What Not to Take

- Do **not** run policies or registered agents outside the sandbox with host privileges (an open TODO in `aide-harness`); Wasm/WAMR capability isolation is Coglet's core advantage here.
- Do **not** force policies into blocking `aide prompt` / `aide ask` subprocess calls; keep policies as first-class event-batch participants on the Coglet router.

## Shipped reference scope

The [reference example](../../examples/cogent-speaker-builder/README.md) ships
the offline manifest validation and deterministic frozen wake-plan replay slice
(#331). It reuses existing guests without runtime changes. The broader live
router concurrency and browser/editor checks below remain unclaimed; see the
example's proof boundary.

## Acceptance Criteria

- [ ] Reference manifest runs `speaker` + `builder` + at least one sandboxed Wasm policy coglet concurrently without blocking user chat.
- [ ] Declarative event and cron wakes trigger cleanly through the router and are replayable from frozen traces.
- [ ] Smoke test demonstrates a Wasm policy coglet interacting with a local browser/editor adapter fixture.

---
status: in-progress
priority: high
issue: 377
source: danielsig/ArcDirector (Arcs, Impact, Reaching a goal, src/conformance/, src/host.ts)
created: 2026-12-04
---

# Arc-style plan programs for the fast loop (impact-gated, replayable)

- **Tracking issue:** [#377](https://github.com/softmax-universe/coglet/issues/377)
- **Reference:** [danielsig/ArcDirector](https://github.com/danielsig/ArcDirector) at [`fb97490`](https://github.com/danielsig/ArcDirector/tree/fb974903bc79e055389d2f460044204aef4cbd6a): [Arcs](https://github.com/danielsig/ArcDirector/blob/master/arc-director/README.md#arcs), [Impact](https://github.com/danielsig/ArcDirector/blob/master/arc-director/README.md#impact), [Reaching a goal](https://github.com/danielsig/ArcDirector/blob/master/arc-director/README.md#reaching-a-goal), [`src/arc/`](https://github.com/danielsig/ArcDirector/tree/master/arc-director/src/arc), [`src/host.ts`](https://github.com/danielsig/ArcDirector/blob/master/arc-director/src/host.ts), [`src/conformance/`](https://github.com/danielsig/ArcDirector/tree/master/arc-director/src/conformance).

## Problem / Motivation

`coglet-fast-loop` gives a `Controller` an async plan (`wants_plan` → `llm.complete` → `parse_plan`), but the plan type `P` is left to each controller. Every coglet that plans (browser assistants, editor assistants, game players) has to invent:

- the language the model writes;
- what happens to a running plan when a new one arrives;
- when a goal counts as done.

ArcDirector has a tested answer to all three for 4–12B models: an **Arc**, a short program over the host's verbs that the game runs step by step.

## Proposed Design

A `coglet-fast-loop::arc` module (guest side, deterministic, no clock):

1. **Program form.** `Step { verb, args, then: if_ok | always | if_failed, let? }`, with nested bodies for `if` / `else`, `loop`, `when(cond, times, rearm, until)`, `choose` and `group`. Text and JSON parse to the same tree. Expressions use the [watch language](watches-and-pinned-laws.md). `fail` holds the latest failure in a chain (`fail.reason`, `fail.verb`), so a later step and the next plan can say why.
2. **Forgiving parse, strict check.** Accept small-model slips the way ArcDirector does: a stray `)` or `,`, a missing closing brace at the end, two calls with no join between them, a bare name as the first argument, and the last parseable block after think tags. Then check verbs and arguments against the coglet's kit. A repair turn says only what was wrong and leaves the bad reply out, so the model writes the plan again rather than copying it.
3. **The interpreter is a pure step.** The program counter, `let` bindings, loop and reaction counters and `fail` live in the fast-loop `State` under `/data`. A step advances only on an `action.outcome` or a tick, so replaying the recorded batches reproduces every byte. This is the part ArcDirector does *not* do (its runner uses open promises), and it's the reason we write our own.
4. **Impact-gated preemption.** Each verb in a kit declares an `impact` in 0–1. What's left of a program scores 1 − ∏(1 − cᵢ), with each verb in a loop body counted once. A new plan or a rethink replaces the running program only while that score is below `rethinking_threshold`. Otherwise it waits for the current action to end. A kill or stop event preempts without the gate. Each plan outcome reports the impact of what ran, so the router can rank a retrospective think.
5. **Goals checked by the world.** A goal may carry `until` (a watch expression). If it does, only the check closes it, and a model `finish_goal` fails with a reason. `drop_goal` is allowed and recorded as dropped, not reached.
6. **Slow-path hygiene** (fast-loop `wants_plan` side):
   - refuse an identical repeated tool call within one think;
   - make `recall` say when it found nothing;
   - share one thinking budget across a whole think;
   - stop a reply that repeats one short run.
7. **Conformance corpus.** Language-neutral JSON fixtures in the shape of ArcDirector's `runs.json`: an arc, the verbs scripted to fail, the expected verbs that ran and the final status. Plus `arcs.json` (text ↔ JSON) and `exprs.json`. Every SDK interpreter (Rust guest first; Python sim and others later) must pass the same files. The host contract is written in the order a port implements it, as `host.ts` is.

## What Not to Take / Non-Goals

- ArcDirector code, its TypeScript runner, or genre verb sets.
- Changing the Wasm ABI or wire protocol: plans still arrive as `llm.reply` in the inbox.
- Making Arc the only plan form. `P` stays generic, and `arc` is the provided one.

## Shipped so far

- `sdk/fast-loop/src/arc.rs` and `arc/text.rs`; `cargo test --locked -p coglet-fast-loop --test arc_conformance` runs the `tests/fixtures/arcs.json` corpus plus the replay, preemption and goal tests (also `--test arc_text --test arc_replay_cli`). [`tools/arc-eval`](../../tools/arc-eval/README.md) scores recorded replies offline.
- Still open: the two-small-model parse-rate report (`tools/arc-eval` has synthetic fixtures only). The `arcs.json` corpus is run by the Rust interpreter only. An unclosed block is rejected rather than repaired.

## Acceptance Criteria

- [x] `cargo test --locked -p coglet-fast-loop --test arc_conformance` passes a corpus of at least 40 fixtures (joins, `if` / `else`, `loop`, `when` with `times` / `rearm`, `let`, `fail.reason`).
- [x] Replay test: a recorded run with a mid-program plan arrival reaches the same `State::digest()` with no model calls.
- [x] Preemption test: a new plan waits while what's left has impact ≥ threshold, and a stop event never waits.
- [x] Goal test: `finish_goal` on an `until` goal fails, and the goal closes on the tick its check turns true.
- [ ] Parse-rate report on two small models: share of valid plans with zero and with one repair turn.

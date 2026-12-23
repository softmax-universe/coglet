---
status: in-progress
priority: high
issue: 378
source: danielsig/ArcDirector (Watches, Laws, Catalog kernels, src/arc/laws.ts)
created: 2026-12-04
---

# Watches and pinned laws as fast-loop wake triggers and reflexes

- **Tracking issue:** [#378](https://github.com/softmax-universe/coglet/issues/378)
- **Reference:** [danielsig/ArcDirector](https://github.com/danielsig/ArcDirector) at [`fb97490`](https://github.com/danielsig/ArcDirector/tree/fb974903bc79e055389d2f460044204aef4cbd6a): [Watches](https://github.com/danielsig/ArcDirector/blob/master/arc-director/README.md#watches), [Catalog kernels](https://github.com/danielsig/ArcDirector/blob/master/arc-director/README.md#catalog-kernels), [Collectives → Laws](https://github.com/danielsig/ArcDirector/blob/master/arc-director/README.md#collectives), [`src/arc/laws.ts`](https://github.com/danielsig/ArcDirector/blob/master/arc-director/src/arc/laws.ts), [`src/expr/`](https://github.com/danielsig/ArcDirector/tree/master/arc-director/src/expr).

## Problem / Motivation

The guarded fast loop (`sdk/fast-loop/src/policy.rs`) escalates to the model on a **failed prediction** (`Surprise`) or a new instruction. Two things are missing:

- **Standing conditions that should wake the slow path even when nothing failed.** Examples: the owner walked away, hunger is low, a stranger is near.
- **Standing reactions that should run with no model call at all.** Examples: stop when told, flee when hurt, return when outside the claim.

Each controller hand-codes these today. The host also has no way to install a rule the model can't argue away.

## Proposed Design

1. **One small expression language** shared with [Arc plans](arc-plan-programs.md). It only reads (no verbs, no `;`). Bindings are `me`, `others` and `items`, plus host kernels: relations (`distance`, `isNear`, `isApproaching`), list filters (`others.nearby(16)`), lists (`count`, `minBy`, `some`), logic, and `changed(x)`. Host functions are registered per kernel, and a missing kernel means its functions are absent. Evaluation is deterministic and metered against the fast-loop `Budget`.
2. **Watches** are named expressions whose value (true counts as 0.51, or a number in 0–1) is a **think score**. The fast loop samples them every N ticks, and a score above ε stages a plan request with reason `watch:<name>`. The score feeds [think scheduling](think-scheduling-and-prefix-cache.md).
3. **Laws** are `{ name, watch, program, times?, rearm?, until? }`. While `watch` is true the loop runs `program` locally, with no model call, ahead of the plan. `rearm` makes the watch stay false for a while before the law runs again, and `times` caps how often it runs. A law running counts as impact 1, so the plan can't preempt it. The prompt shows laws as sentences ("flee: when isHurt(me), it runs goto(Home)"), not programs, so small models don't copy them back into plans.
4. **Pinned vs. writable.**
   - `pinned_watches` and `pinned_laws` come from the coglet's config or grant. The model can't replace, edit or remove them, and trying fails with a reason.
   - Writable ones are managed by plan steps (`watch`, `unwatch`, `law`, `unlaw`) only when the kit grants those verbs. These run in program order like any step.
   - Pinned rules are how a product puts its own rules into reflexes (for example: stop on owner "stop", stay within the granted browser origin). The adapter still enforces every rule.
5. **Recorded like everything else.** Watch and law changes are state in `/data`, and each firing is a journal entry with its reason, so replay and the optimizer can see why a coglet woke or reacted.

## What Not to Take / Non-Goals

- ArcDirector's sight, hearing and map stringifiers (product-specific; they belong in adapters).
- Clock-based sampling: the interval is in ticks, or the host's game time from the event, never wall time.
- An ABI change. This is guest SDK code.

## Shipped so far

- `sdk/fast-loop/src/watches.rs` with `pinned_watches`/`pinned_laws`, `times`/`rearm`/`until`, kit-granted writable rules and journaled `watch:<name>` reasons; `cargo test --locked -p coglet-fast-loop --test watches_laws` covers zero-`llm.complete` firing, `times`/`rearm`, refused model `unlaw` of a pinned law, exactly-one rising-edge plan request and replay to the same digest (plus `law_replay_cli` and `watch_arc_expr`).
- `sdk/fast-loop/tests/fixtures/exprs.json` runs as both watch and Arc expressions (`--test watch_arc_expr --test expr_arc_parity`). Like ArcDirector's `exprs.json` it tables expressions against expected values or refusals, but each case is a JSON AST with its own observation, not expression text with a truth score in one shared world.
- Still open: a watch's numeric score is only compared with its `epsilon`; the staged request carries the `watch:<name>` reason and not the score, so it does not yet feed [think scheduling](think-scheduling-and-prefix-cache.md).

## Acceptance Criteria

- [x] `cargo test --locked -p coglet-fast-loop --test watches_laws`:
  - a pinned law fires with zero `llm.complete` calls;
  - `times` and `rearm` are honoured;
  - a model `unlaw` of a pinned law fails with a reason.
- [x] A watch going true stages exactly one plan request, with reason `watch:<name>` in the journal.
- [x] Expression fixtures (shape of ArcDirector's `exprs.json`) are shared with the Arc conformance corpus.
- [x] Replay of a run with law firings reaches the same `State::digest()`.

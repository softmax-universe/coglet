---
status: in-progress
priority: medium
issue: 381
source: danielsig/ArcDirector (Think queue, Prompt prefix, Inference)
created: 2026-12-04
---

# Priority think scheduling across many minds, and a stable prompt prefix

- **Tracking issue:** [#381](https://github.com/softmax-universe/coglet/issues/381)
- **Reference:** [danielsig/ArcDirector](https://github.com/danielsig/ArcDirector) at [`fb97490`](https://github.com/danielsig/ArcDirector/tree/fb974903bc79e055389d2f460044204aef4cbd6a): [Mind queue](https://github.com/danielsig/ArcDirector/blob/master/arc-director/README.md#mind-queue), [Think queue (details)](https://github.com/danielsig/ArcDirector/blob/master/arc-director/README.md#think-queue-details), [Prompt prefix](https://github.com/danielsig/ArcDirector/blob/master/arc-director/README.md#prompt-prefix), [`src/think/`](https://github.com/danielsig/ArcDirector/tree/master/arc-director/src/think). Related: [in-memory inference lease](in-memory-inference-lease-and-call-attribution.md) (#329), [per-step cost](per-step-cost-and-snapshot-start.md) (#373).

## Problem / Motivation

A shared runtime can host many browser/editor assistants, each with a fast loop and an occasional slow-path model call. When many coglets want the model at once, the router either serves them first come, first served or overloads the GPU. Cost per helper-hour then depends on **which** thinks run and **how much of each prompt is cached**. ArcDirector keeps one consumer GPU busy for a cast of NPCs with two cheap rules.

## Proposed Design

1. **Rank who thinks next.** Each pending plan request has a score: watch score (see [watches](watches-and-pinned-laws.md)), a major event, a plan that ended (scored by the impact of what ran; a failed one at least 0.5) or a low rethink. The router multiplies that score by a recency factor, which is 0.51 just after the coglet's last think and rises linearly to 1 over half the rethink interval. Highest first; ties go to `rank`. A request scoring below ε is dropped. Reasons travel as short `why` strings into the journal.
2. **Slots and waves.** Each model route has `max_parallel` slots. When a slot frees while others are still generating, new thinks wait until the model is idle or `batch_wait` has passed, then start together, because a new prefill stalls decoding for every slot. This is router and adapter policy, not guest code.
3. **A stable prompt prefix.** SDK prompt builders follow one layout:
   - **System message:** identity, standing instructions and the kit's verb list. These change only on a real life change, never per tick.
   - **User message:** everything that changes (observation, events, goals, running program).
   - **One fixed reply schema** for every coglet of a kind, so the bytes match across minds. The per-coglet kit is checked after parsing.
   - Flipping verbs or tools per tick is a lint warning, because it breaks the cached prefix.
   - A `compact` prompt mode drops game-independent rules for models fine-tuned on our prompts.
4. **Measure it.** Per route: prefix-cache hit rate, queue wait p50/p99 by reason, and thinks dropped below ε.

## What Not to Take / Non-Goals

- LM Studio and wllama loaders, and GPU-memory guessing.
- Wall-clock reads in guests. The queue lives in the router, and guests only emit scores and reasons.
- Replacing grants or budgets. Ranking runs inside existing `llm.*` limits.

## Shipped so far

- `crates/coglet-llm/src/think_queue.rs` and `think_dispatch.rs` (score x recency ranking, epsilon drop, slots and `batch_wait` waves, per-route/reason wait quantiles) with a 50-coglet ordering test, wave tests (`cargo test --locked -p coglet-llm --test think_queue --test think_dispatch`) and `think_queue_replay` (`--test think_queue_replay_cli`); `sdk/fast-loop/tests/prompt_prefix.rs` lints kit changes between consecutive thinks; `tools/offline/prefix-cache.md` compares recorded runs offline.
- Still open: the measured prefix-cache hit rate before/after the layout on a recorded multi-assistant run (only the offline comparison tool exists, no recorded result). Router ranking is off unless `configure_think_dispatch` is called (only tests call it), and the `compact` prompt mode is not in the fast-loop prompt builder.

## Acceptance Criteria

- [x] A router test with 50 simulated coglets: higher scores are served first, and a coglet that just thought yields to an equal-score one that didn't.
- [x] Wave test: with `batch_wait`, new requests start together and none starts while the route is mid-decode, unless the wait has passed.
- [x] Prompt-builder lint flags a kit change between two consecutive thinks of one coglet.
- [ ] Measured prefix-cache hit rate on a recorded multi-assistant run, before and after the layout.

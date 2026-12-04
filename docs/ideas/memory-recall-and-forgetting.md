---
status: idea
priority: medium
issue: 382
source: danielsig/ArcDirector (Memory, src/memory/store.ts, src/mind/MindMemory.ts)
created: 2026-12-04
---

# Memory recall ranking, power-law forgetting and per-reader perspective

- **Tracking issue:** [#382](https://github.com/softmax-universe/coglet/issues/382)
- **Reference:** [danielsig/ArcDirector](https://github.com/danielsig/ArcDirector) at [`fb97490`](https://github.com/danielsig/ArcDirector/tree/fb974903bc79e055389d2f460044204aef4cbd6a): [Memory](https://github.com/danielsig/ArcDirector/blob/master/arc-director/README.md#memory), [`src/memory/store.ts`](https://github.com/danielsig/ArcDirector/blob/master/arc-director/src/memory/store.ts), [`src/mind/MindMemory.ts`](https://github.com/danielsig/ArcDirector/blob/master/arc-director/src/mind/MindMemory.ts). Every idea considered is in the [CraftMax ArcDirector catalog](https://github.com/softmax-universe/craftmax/blob/main/docs/ideas/arcdirector-catalog.md). Related: [narrator diary](narrator-diary-and-run-aligned-compaction.md) (#328), [two-timescale attention context](two-timescale-attention-context.md) (#342).

## Problem / Motivation

`coglet-memory` gives us a bounded, deterministic inverted index (ADR-0048): AND lookup, ascending IDs, **no ranking**. Every coglet that needs "what should I remember now" has to build ranking, decay and sharing itself. Helpers and villagers need all three: what this villager saw versus what the town knows, and old chatter fading while a promise to the owner doesn't.

## Proposed Design

A ranking and decay layer above the index (guest SDK, deterministic), with these parts:

1. **One pool, many readers.** Each record has `known_by` (IDs, set by code from who witnessed it, never by a model) and `writer`. A coglet's view is the records its subject knows. A group's view is what its members know, with a `PerCharacter` or `Shared` sharing policy. A member that leaves keeps only what it witnessed.
2. **Point of view when rendered.** Records store IDs, and each reader sees itself as "you" and others by the name *it* knows them by. Text inside quotes is left alone.
3. **Recall score.** Recall takes the top K by score: word overlap, matching tags and (optionally) embedding similarity, times the record's `weight`. Embedding similarity counts only above a baseline of "memories of nothing in particular", which puts small and large embedding models on one scale. Embeddings are **adapter results**, recorded in the journal, so replay needs no model.
4. **Forgetting.** Recall chance is `(1 + 19/81 · t / stability)^-0.5`, the FSRS power law, where `t` is memory-days since last use (event time × `forgetfulness`, never wall time).
   - Stability starts at 1 for an episode and 4 for a fact, times the record's weight.
   - Each use multiplies stability by `1 + 15 × (how far it had faded)`, so a coglet that thinks often doesn't out-remember one that thinks rarely.
   - Pinned records never fade.
   - A `forget_faded()` sweep (sleep) drops records below 25% and folds repeats into the newest.
5. **Unbidden recall.** At most one extra record may enter a prompt unasked when it matches what is perceived, with a cooldown so the same one doesn't keep returning.
6. **Last-seen state.** One "last saw" row per thing per reader, with its state. A change or a disappearance is told once ("Chest was full when you last saw it. Now it is empty.").

## What Not to Take / Non-Goals

- Changing ADR-0048's index contract. This sits on top of it and keeps its limits.
- Unrecorded embedding calls, or embeddings saved as authoritative state.
- Feelings, interests and name books (game features). Possibly later for villagers.

## Acceptance Criteria

- [ ] Deterministic tests: a record unused for 10 memory-days of an episode has recall chance ≈ 0.5, and one reused weekly stays above 0.75 after a long gap (ArcDirector's stated curve).
- [ ] Two readers of one pool see the same record in their own person, and a member that leaves keeps only witnessed records.
- [ ] Replay test: a run that uses embedding-ranked recall replays to the same state digest with the embedding adapter offline.
- [ ] Last-seen diff is told once and then not again until the state changes.

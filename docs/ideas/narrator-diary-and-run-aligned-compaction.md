---
status: in-progress
priority: high
issue: 328
source: softmax-universe/aide-harness
created: 2026-12-02
---

# First-Person Narrator Diary & Run-Aligned Context Compaction

- **Tracking issue:** [#328](https://github.com/softmax-universe/coglet/issues/328)
- **Reference repos:** `softmax-universe/aide-harness` (`narrator.js`, `compaction.js`, `TODO.md`)

## Problem / Motivation

When multiple coglets cooperate inside one cogent (e.g., a user-facing speaker, background builders, and specialized tool/game coglets), sharing full transcripts across coglets explodes context budgets, while sharing nothing causes cross-coglet amnesia. Meanwhile, naive token-count compaction cuts in the middle of a turn/batch and loses awareness of what sibling coglets did concurrently.

## Reference Implementation (`aide-harness`)

- **`narrator.js` (fast loop):** A stateless narrator runs after each completed agent run and appends a concise first-person diary entry describing what the cogent as a whole just did. Recent entries are injected into every agent at session start.
- **Slow reflection loop (scoped in `aide-harness/TODO.md`):** A periodic slower pass reads accumulated diary entries and distills durable goals, user preferences, and lessons learned so short-term entries don't have to carry old threads forever.
- **`compaction.js`:**
  1. Tracks run start timestamps in a sidecar file (`runs`) and caps retained raw history to whole runs (`RUNS_KEPT = 5`), never cutting mid-turn.
  2. Feeds the last 50 diary entries into the compaction summarizer with an explicit precedence rule: *"Where an entry and the conversation disagree about what this agent did, the conversation is right."*

## Proposed Design

1. **Hub-level Cogent Diary:** Add an append-only diary log per cogent, updated by a dedicated narrator coglet subscribed to run-completion events.
2. **Two-speed reflection:** Support both a fast per-run narrator (recent situational awareness) and a scheduled slow reflector that promotes durable facts/aims into long-term cogent memory.
3. **Run-aligned compaction hook:** In LLM-backed coglet sessions, align compaction cuts to whole event-batch / run boundaries and pass recent diary context to the summarizer while keeping the coglet's own transcript authoritative on conflicts.

## Shipped so far

- `sdk/memory` diary, run-aligned cut and frozen trace (`cargo test --locked -p coglet-memory --test diary --test diary_compaction_cli`).
- [`coglets/narrator`](../../coglets/narrator/README.md) records entries from explicit `narrator.command` events, plans compaction and can request a summary over `llm.complete` (`cargo test --locked -p coglet-narrator --test guest`). The compaction tests check the summarizer prompt, not a model's summary.
- An operator can opt a coglet into reporting its own committed runs to the narrator over [cogent messages](../../spec/cogent-namespace.md) ([setup and limits](../../coglets/narrator/README.md#opt-in-delivery-from-another-coglet)). A runtime-level test with a scripted sender and the compiled narrator shows one entry per report, none added by retry or restart, and the sender's next run committing before the narrator steps (`cargo test --locked -p coglet-narrator --test delivery`).
- Still open: the runtime emits no run-completion event and no shipped coglet sends the report. The [fast-loop concierge](../../coglets/fast-loop/README.md#run-aligned-compaction-opt-in) can apply a caller-provided compaction of its oldest exchanges to the request it sends (opt-in; `cargo test --locked -p coglet-fast-loop-reference --test concierge --test replay`). No shipped component produces that file from a narrator plan and summary. The narrator README lists no automatic summarization or automatic cross-coglet sharing.

## Acceptance Criteria

- [x] Narrator coglet produces deterministic diary entries on run completion without blocking the active coglet (opt-in: the coglet reports its own committed run).
- [x] Compaction never splits a turn/batch mid-flight and incorporates recent diary entries into summaries.
- [x] Replay tests verify that diary injection is recorded as an explicit input boundary in frozen traces.

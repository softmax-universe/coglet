---
status: shipped
priority: high
issue: null
source: neurips-2026-cl-workshops
created: 2026-12-12
proposal_id: prolong-programmatic-journal-and-explicit-state
origin: neurips-2026-cl-workshops
subsystem: [journal, runtime, db]
touched_paths: [sdk/guest-rust/src/explicit_state.rs, sdk/guest-rust/tests/explicit_state.rs]
critic_verdict: pending
requires_human_choice: false
estimate:
  slices: 1
  cost_usd_p50: 3.5
  cost_usd_p90: 9.0
  wall_minutes_p50: 25.0
  wall_minutes_p90: 60.0
  runs_p50: 2
  runs_p90: 4
  judge_revisions_p50: 0.0
  judge_revisions_p90: 1.0
  basis: cold-start prior
---

# PRO-LONG Programmatic Lossless Journal Querying & Compact Explicit Owned-DB State

## 0. Offer Brief

- **Target & Payoff:** Combine **PRO-LONG** (programmatic search over a lossless interaction journal instead of lossy semantic summaries) with **4 KB Explicit State** (tiny, round-trip-consistent explicit owned-DB state) to eliminate long-horizon memory decay in coglets.
- **Paper Sources (NeurIPS 2026):**
  - *PRO-LONG: Programmatic Memory Enables Long-Horizon Reasoning* — Alexis Fox, Junlin Wang, Paul Rosu, Bhuwan Dhingra (CL4FMAgents 2026 Oral #47)
  - *Where Should a World Model Keep the World? 4 KB of Explicit State Beats Both Implicit Memories* — Runkang Yang (CWM 2026 Spotlight, [OpenReview](https://openreview.net/forum?id=SLtYRMy9At))
- **Mechanism & Non-Goals:** Deterministic read-only journal query surface + bounded explicit state block in coglet runtime; no unrestricted shell execution inside Wasm sandboxes.

## Problem / Motivation

- *PRO-LONG (Oral)* shows that for long-horizon exploratory tasks, keeping a **complete, structured, lossless interaction log** and letting the agent query it programmatically (filter/grep/aggregate) decisively beats lossy context summarization and noisy vector retrieval.
- *4 KB of Explicit State (CWM Spotlight)* proves that a tiny explicit external state buffer (~4 KB) achieves near-perfect round-trip consistency over arbitrarily long horizons—completely sidestepping the horizon decay and catastrophic forgetting of fixed-capacity implicit memories.

## Proposed Design

1. **Programmatic Journal Query Tool (`PRO-LONG`):**
   - Expose a bounded, read-only structured query interface over the coglet's lossless journal (filter by `step_range`, `event_kind`, `entity`, regex/substring match, and aggregation counts) so reasoning coglets can inspect exact past observations on demand without stuffing history into the prompt.
2. **Compact Explicit State Slice (`<= 4 KB`):**
   - Standardize a compact, deterministic `explicit_state` slot (capped at 4 KiB canonical JSON/CBOR) inside each Database/Router coglet that holds round-trip-critical invariants (active bindings, spatial/world coordinates, pending obligations) and is always injected verbatim—never summarized.

## What Not to Take / Non-Goals

- Giving sandboxed Wasm guests raw host filesystem or shell `grep` access (queries run strictly through the host's capability-checked journal adapter).
- Replacing full archival replay journals with the 4 KB state slice (the two are complementary: 4 KB hot invariants + lossless programmatic cold log).

## Acceptance Criteria

- [ ] (journal half, tracked by #766) A coglet runtime test replays a 1,000-step journal, verifies programmatic queries return exact historical observations in `< 50 ms`, and confirms round-trip consistency of the `<= 4 KiB` explicit state slice across restarts.
- [ ] Capability tests verify the journal query interface cannot read outside the coglet's own namespace.

## Status & Outcome

- **Explicit-state half: implemented** in `sdk/guest-rust/src/explicit_state.rs`. Each guest owns a deterministic canonical CBOR slot capped at 4096 bytes at `/data/explicit_state.cbor`. Reads require bounded host support. Over-cap updates preserve the previous state and durable slot. LLM staging appends every canonical byte as delimited lowercase hex to the supported `prompt` or `user` text, where the provider's existing prompt-byte limit applies. The SDK tests cover exact round trips and staging refusals. The host qualification in `sdk/guest-rust/tests/explicit_state/` exercises two separate WAMR filesystem namespaces, WAL reopen, over-cap refusal and offline HTTP request preparation.
- **Journal-query half:** covered by the bounded journal query CLI (#766); the 1,000-step `< 50 ms` replay criterion above belongs to that work. #766 merged on 2026-12-14; both implementation halves are now shipped.

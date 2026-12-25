---
status: in-progress
priority: high
issue: 759
source: neurips-2026-cl-workshops
created: 2026-12-12
proposal_id: discern-preserve-at-write-and-belief-ledgers
origin: neurips-2026-cl-workshops
subsystem: [hub, memory]
touched_paths: []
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

# DISCERN Preserve-at-Write / Resolve-at-Read & Transactional Belief Ledgers for Hub Memory

## 0. Offer Brief

- **Target & Payoff:** Prevent silent memory corruption in Cogent dual hub memories by separating **lossless write preservation** from **read-time disambiguation/abstention** (`DISCERN`), pairing mutable world beliefs with executable **cash-out tests** (`Belief Ledgers`), and tracking **contradiction density**.
- **Paper Sources (NeurIPS 2026):**
  - *DISCERN: Preserve at Write, Resolve at Read for Persistent LLM-Agent Memory* — Chirag Ahuja, Vladislav Tanov, Ramcharan Kakarla, Jonathan Taws (CL4FMAgents 2026)
  - *Belief Ledgers: Claim-Level Continual Revision for World Models* — Enrique Zueco, David Scott Lewis, Haley Yi (CWM 2026, [OpenReview](https://openreview.net/forum?id=OnzyQjqTXz))
  - *Measurable by Construction: Contradiction Density and the Evaluation of Belief-Forming Memory* — Manas Vardhan, Yug Aditi Gupta (CLEA 2026, [PDF](https://clea-neurips.github.io/papers/CLEA2026_12.pdf))
- **Mechanism & Non-Goals:** Memory write/read contract and claim-ledger table in the Cogent Hub / Database coglet; no embedding-only overwrite heuristics.

## Problem / Motivation

*DISCERN* proves that standard retrieval recall is nearly saturated—the real failure mode in persistent multi-session agents is **resolution**: entity collisions, superseded temporal states, and overconfident answers when evidence is insufficient. Destructively summarizing or overwriting conflicting facts at write time destroys the provenance needed to resolve them later. Meanwhile, *Belief Ledgers* models continual revision as an ACID-like transaction: each claim pairs a proposition with an executable **cash-out test**, and a state update is only committed if previously verified claims still pass (or are explicitly refuted/superseded).

## Proposed Design

1. **Preserve at Write (Append-Only Provenance):**
   - Never destructively merge or overwrite conflicting observations in hub memory at write time; store timestamped, source-attributed claim records with explicit `supersedes` / `conflicts_with` edges.
2. **Resolve at Read + Explicit Abstain:**
   - Perform entity disambiguation and temporal state resolution at query time using the claim graph; return a typed `InsufficientEvidence / Abstain` result rather than hallucinating a merge when unresolved conflicts exist.
3. **Transactional Belief Ledger & Contradiction Density Metric:**
   - For high-stakes world/device state claims, attach a lightweight deterministic **cash-out check** (e.g., sensor `pull` or DB invariant query).
   - Expose a `contradiction_density` diagnostic metric (unresolved conflicting claims per 100 active claims) in hub health/doctor checks.

## What Not to Take / Non-Goals

- Heavy external graph databases (implement cleanly on Coglet's existing SQLite/owned-DB layer).
- Blocking low-latency sensory ingestion on synchronous LLM conflict resolution.

## Shipped so far

- `sdk/memory` `coglet_memory::belief`: an opt-in, in-process ledger. Observations are append-only with source and time, explicit `Conflicts` / `Supersedes` / `Refutes` edges, typed abstention, caller-evaluated cash-out results and `contradiction_density` (`cargo test --locked -p coglet-memory --test belief`; contract in [BELIEF.md](../../sdk/memory/BELIEF.md)).
- `coglets/memory` uses that ledger in its opt-in coworld belief transactions ([README](../../coglets/memory/README.md#transactional-coworld-beliefs-opt-in-sdk-ledger); `cargo test --locked --manifest-path coglets/memory/Cargo.toml --test coworld_beliefs`, a public host seam rather than live WAMR).

Still open:

- Hub memory. `coglet-hub` does not use the ledger, so criterion 1 is proven for the SDK library only and stays unchecked.
- A contradiction density diagnostic in Hub health/doctor checks.
- Running cash-out checks. The ledger compares result strings the caller supplies; it never pulls a sensor or queries a database.

## Acceptance Criteria

- [ ] Hub memory tests demonstrate two conflicting timestamped writes are both preserved with provenance, and read-time resolution returns the current state (or explicit `Abstain` on ambiguous entity collision).
- [x] A Belief Ledger transaction rejects a state update that breaks an existing claim's cash-out test unless an explicit supersession is recorded. (SDK library; an explicit refutation also retires the obligation. Test `atomic_cash_out_obligations_and_explicit_exceptions`.)
- [x] `contradiction_density` is computed deterministically over a test ledger fixture. (SDK library. Tests `density_denominator_counts_distinct_active_claims_not_edges` and `snapshot_reload_replays_exactly_and_rejects_corruption`.)

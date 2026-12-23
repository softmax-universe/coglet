---
status: in-progress
priority: medium
issue: null
source: neurips-2026-cl-workshops
created: 2026-12-12
proposal_id: minimal-invoke-harness-and-memcryst-skill-coevolution
origin: neurips-2026-cl-workshops
subsystem: [router, runtime, skills]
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

# Minimal Recursive Invoke Primitive & MemCryst Bidirectional Memory-Skill Coevolution

## 0. Offer Brief

- **Target & Payoff:** Simplify coglet orchestration around a minimal recursive `invoke` primitive (`Harness as a Language`), add outcome-weighted **bidirectional memory-skill coevolution** (`MemCryst`), and compile recurring LLM episodes into persistent executable Wasm/policy programs (`Continual Policy Programming`).
- **Paper Sources (NeurIPS 2026):**
  - *Harness as a Language: A Minimalist Agent Framework With Maximal Expressivity* — Zhening Li, Joshua Liu, Mateja Vukelic et al. (TTCL 2026)
  - *Bidirectional Coevolution of Memory and Skills for Lifelong LLM Agents (`MemCryst`)* — Tianyi Xu, Huazheng Wang (TTCL 2026)
  - *Continual Policy Programming for LLM Agents: Learning Executable Policies from Online Experience* (TTCL 2026)
- **Mechanism & Non-Goals:** Focused design spike for Router/Factory coglets; preserves Wasm capability isolation and `stdpatch` safety boundaries.

## Problem / Motivation

Three TTCL 2026 papers converge on the exact Coglet thesis:
1. **Harness as a Language:** Complex long-horizon workflows, memory, and self-improvement emerge from a *single* minimal recursive `invoke` code primitive rather than brittle, bespoke orchestration scaffolding.
2. **MemCryst:** Episodic memory and reusable conditional skills co-evolve bidirectionally—and crucially, task outcomes update the **retrieval influence weight** of the exact records served *without rewriting their text*, avoiding drift/hallucination during consolidation.
3. **Continual Policy Programming:** Compiling repeated online LLM decisions into persistent executable policies lets a frozen LLM accumulate deterministic behaviors over time at near-zero inference cost.

## Proposed Design

1. **Minimal `invoke` Composition Contract:**
   - Audit Router coglet control-flow primitives against a single typed `invoke(target_coglet, payload, budget)` call to identify redundant orchestration scaffolding eligible for deletion (Delete-Before-Patch).
2. **Outcome-Weighted Retrieval Influence (`MemCryst`):**
   - Track `(record_id, served_in_episode_id, outcome_score)` in hub memory and update a scalar `retrieval_weight` per memory/skill record without mutating the underlying text—promoting proven records and demoting unhelpful ones deterministically.
3. **Episode-to-Coglet Compilation Path (`Continual Policy Programming`):**
   - Define the Factory coglet promotion pipeline from high-frequency, high-weight conditional skills into deterministic Wasm coglets emitted via `stdpatch` (FD 3).

## What Not to Take / Non-Goals

- Unbounded recursive `invoke` without explicit depth/token/cost budgets (every `invoke` inherits a strictly decreasing budget).
- Auto-deploying compiled policies without existing sandbox/signature verification.

## Acceptance Criteria

- [x] A prototype test demonstrates outcome-weighted retrieval ranking over 50 simulated episodes where unhelpful memories drop below helpful ones without text mutation.
- [x] Budgeted recursive `invoke` tests prove depth/budget exhaustion fails closed deterministically.

## Evidence & Outcome (2026-12-23)

Both criteria are met at prototype level, by these tests:

- Ranking: `fifty_episodes_rank_helpful_above_unhelpful_without_touching_records` in
  [`influence.rs`](../../sdk/memory/tests/influence.rs). The Memory coglet uses the same ledger.
- Fail-closed budgets: `invoke_exhaustion_fail_closed` and `invoke_replay_identical` in
  [`invoke_budget.rs`](../../crates/coglet-runtime/tests/invoke_budget.rs).

Status stays `in-progress`. Still open from the proposed design:

- `InvokeJournal` only does budget accounting. No runtime or Router path calls it, and the audit of
  Router control flow against `invoke` is not recorded here.
- The pipeline that promotes high-weight skills into Wasm coglets through `stdpatch` is not built.

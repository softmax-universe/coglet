---
status: in-progress
priority: high
issue: 655
source: ClawMMU (arXiv:2610.28093), Keep the Receipts, Kernel-Managed Shared Memory (arXiv:2609.10144), Exact Invalidation, STRATA, Attributing Agent Learning (NeurIPS 2026 AgenticOS)
created: 2026-12-11
---

# ClawMMU memory quarantine, revocation counters, write barriers, and evolutionary chains

- **Tracking issue:** [#655](https://github.com/softmax-universe/coglet/issues/655)
- **References:**
  - *ClawMMU: Protection-Coherent Virtual Memory for Stateful LLM Agents* — Jinhao Hu, Bardia Mohammadi, Laurent Bindschaedler, et al. ([arXiv:2610.28093](https://arxiv.org/abs/2610.28093))
  - *Keep the Receipts: Deletion Is the Only Catastrophic Action in LLM Context Curation* — Medha Ravi (NeurIPS 2026 AgenticOS)
  - *Kernel-Managed Shared Memory for System-Wide Personalization* — Ryan Lum, Yongfeng Zhang ([arXiv:2609.10144](https://arxiv.org/abs/2609.10144))
  - *What Must Agent Memory Preserve? Representation Contracts for Exact Invalidation* — Mateo Petel (NeurIPS 2026 AgenticOS)
  - *STRATA: Spatiotemporal Alignment of Agentic Memory for Long-Horizon Preference Tracking* — Sahil Gupta, Derek Liu (NeurIPS 2026 AgenticOS)
  - *Attributing Agent Learning: Beyond Post-Experience Accuracy* — Diana Alvarado Sequeira, Zhao Gao (NeurIPS 2026 AgenticOS)
- **Related docs:** [`MemoryCoglet`](../cogent-design/cognitive-architecture.md#memorycoglet), [Memory recall ranking, power-law forgetting and per-reader perspective](memory-recall-and-forgetting.md) (#382), [Three-tier handoff notes & preserved weak-evidence/rejected ledger](handoff-notes-and-evidence-ledger.md) (#334).

## Problem / Motivation

Today `MemoryCoglet`'s `MemoryWrite` supports `supersedes: Id?`, and `MemoryResult` states *"Superseded notes are left out."* Meanwhile, CAOS forks and checkpoint restores can roll back memory pages alongside agent state, and `Journalist` / `Code Optimizer` consume shared notes alongside untrusted external observations. Six NeurIPS 2026 AgenticOS findings pinpoint concrete failure modes in this model:

1. **Silently dropping or deleting superseded notes destroys recall:** *Keep the Receipts* shows deleting superseded turns drops accuracy **-15.2 pts** (**-17.3 pts** multi-session), and `CURRENT`/`OUTDATED` tags add just +0.8 pts; placing potentially superseded facts in a below-divider **quarantine tier** matches or beats labeling across resolver error $\epsilon \in [0, 0.5]$.
2. **Untrusted provenance can launder into policy & survive checkpoint restores:** *ClawMMU* shows LLM compaction/summarization can lift untrusted `Evidence` into `Policy`, and restoring checkpoints revives revoked grants unless revocation counters live **out-of-band** from checkpointed memory.
3. **Stale cross-coglet reads & lossy invalidation:** Without write-before-read sequence barriers (*Kernel-Managed Shared Memory*: 0/450 privacy leaks, +2.4–4.0 pts, -15–61% latency vs. Mem0), readers observe torn/stale updates; naive compaction also breaks transitive invalidation (*Exact Invalidation*), while flat keyword tags miss temporal preference evolution (*STRATA*: 61.6% PersonaMem, 86.4% LongMemEval, +6.8 pp multi-session).
4. **Commit counts do not prove learning:** *Attributing Agent Learning* found sham histories still produced **45 non-target commits** across 288 runs, requiring causal sham/restart/rollback controls.

## Proposed Design

1. **ClawMMU IFC Descriptors & Out-of-Band CAOS Revocation (`MemoryCoglet` + `coglet-runtime`):**
   - Attach `(owner, scope, origins, authority)` descriptors to `MemoryRecord` entries and enforce Biba low-water-mark IFC across `map`, `derive` ($\min$-authority inheritance so LLM-derived notes from `Evidence` never lift to `Policy`), `reload`, and `authorize`.
   - Store monotonic revocation counters **outside CAOS checkpoints** so checkpoint restore / fork replay cannot resurrect revoked sharing policies or stale credentials.
2. **Below-Divider Quarantine Tier & Evolutionary `supersedes` Chains (`MemoryCoglet` + `Journalist`):**
   - Never hard-delete superseded `MemoryWrite` records. Keep active records above a reference divider and demote superseded entries (`supersedes` + `valid_from`–`valid_until` chains) into a dated **below-divider quarantine tier** returned on deep/conflict queries.
   - Traverse evolutionary chains asynchronously in `Journalist` rather than on `coglet-fast-loop` hot paths.
3. **Fail-Closed Write Barriers & Exact Invalidation Graphs:**
   - Add `owner_coglet` + `sharing_policy` fail-closed read enforcement and per-entity monotonic write-before-read sequence barriers between `Journalist` / `Optimizer` and reader coglets.
   - Preserve the minimal exact-invalidation invariant `(invalidated_set, reachability_edges -> still_valid_targets)` (plus trigger IDs where cause-labelled audits are needed) when compacting derived artifacts, dropping edges into already-invalid targets.
4. **Causal Attribution Controls:**
   - Gate `MemoryCoglet` / `Journalist` improvements with two-link causal evals (experience → persistent `/data` change → later task gain) using sham-history, blocked-persistence, restart, and rollback controls.

## What Not to Take / Non-Goals

- **Per-object LLM importance scoring in working memory:** *Measure Before You Manage* (`arXiv:2608.31057`) showed auxiliary LLM importance scorers add +40–50% wall time with no held-out gain; prefer type-aware pointer-recoverable eviction (`recall_object`).
- **Eager per-branch full-text indexing on CAOS forks:** *Content-Addressed Workspace Branching* showed eager indexing destroys scaling; defer indexing lazily.
- **Replacing `/data` deterministic replay or `spec-v0` ABI:** Sequence barriers and IFC descriptors stay compatible with deterministic `coglet replay`.

## Acceptance Criteria

- [x] **IFC & out-of-band revocation test** (`sdk/memory/tests/quarantine.rs`, `sdk/memory/tests/barrier.rs`): Deriving a summary from `Evidence`-tagged and `Policy`-tagged notes produces `authority = Evidence` ($\min$-authority), and restoring an older CAOS checkpoint after bumping the out-of-band revocation counter still blocks access to the revoked scope fail-closed.
- [x] **Below-divider quarantine receipts & `supersedes` test** (`sdk/memory/tests/quarantine.rs::quarantine_keeps_superseded`, `refusal_is_atomic_and_receipts_cannot_be_overwritten`): Superseding a note retains the prior dated receipt below the deep-recall divider, with zero hard-deletes and atomic refusal. Covered by the existing `coglet_memory::quarantine` component.
- [x] **Caller-owned evolutionary traversal & exact invalidation** (`coglet_memory::invalidation`, `sdk/memory/tests/invalidation.rs::{three_note_supersedes_chain,exact_invalidation_excludes_invalid_targets,cycle_and_bounds_refuse,replay_is_identical}`): An off-fast-loop immutable snapshot library walks declared provenance/reachability/supersedes edges, retaining trigger-to-not-yet-invalidated target pairs through invalidated intermediates and unique evolutionary heads. Cycles, ambiguous terminals, malformed/dangling references and node/edge/depth/work/output limits refuse atomically. Its executable module example is the embedding API; this does not wire a Journalist scheduler or authorize any reads. Receipts and live quarantine/revocation checks remain authoritative.
- [x] **Durable out-of-band counter restart/rollback test** (`sdk/memory/tests/revocation.rs::restore_older_checkpoint_keeps_revoked_grant_revoked`, `counter_is_monotonic_and_survives_restart`): Native `coglet_memory::revocation` persists monotonic generations in a separately owned, locked journal. Trusted embeddings keep that journal outside checkpoint/fork trees, reopen it on restart, and authorize all inherited grant bindings against current generations. Missing/corrupt journals refuse; fresh consent cannot refresh stale bindings. This opt-in component does not wire the journal into CAOS or the runtime.
- [x] **Write-before-read barrier & privacy test** (`coglet_memory::barrier`, `sdk/memory/tests/barrier.rs`; the in-process store is the component, wiring into `Journalist`/`memory.query` is separate): Concurrent `Journalist` write + reader `memory.query` never observes stale pre-barrier state once sequence-pinned, and cross-owner queries without a matching `sharing_policy` fail closed (0 leaks).
- [x] **Sham/restart/rollback attribution benchmark** (`coglet_memory::barrier::attribute`, offline component gate): Evaluating a `MemoryCoglet` learning change against sham history, restart, and rollback controls confirms gains disappear under sham/blocked-persistence baselines before promotion.

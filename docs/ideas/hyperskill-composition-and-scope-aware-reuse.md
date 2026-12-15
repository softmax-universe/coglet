---
status: in-progress
priority: high
issue: null
source: neurips-2026-cl-workshops-batch2
created: 2026-12-12
proposal_id: hyperskill-composition-and-scope-aware-reuse
origin: neurips-2026-cl-workshops-batch2
subsystem: [skills, memory, router]
touched_paths: [sdk/fast-loop/src/hyperskill.rs, sdk/fast-loop/tests/hyperskill.rs]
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

# HyperSkill Composable Skill Hypergraphs & Scope-Aware Experience Reuse

## 0. Offer Brief

- **Target & Payoff:** Upgrade coglet skill capsules from flat isolated entries into a **composable skill hypergraph** (`HyperSkill`) with explicit **scope profiles** (`Skill Profile`) so skills compose across multi-coglet workflows without firing on mismatched domains.
- **Paper Sources (NeurIPS 2026):**
  - *HyperSkill: Self-Evolving LLM Agents via Hypergraph-Structured Skill Memory* — Ruiyao Xu, Tiankai Yang, Wei-Chieh Huang (CLEA 2026, [PDF](https://clea-neurips.github.io/papers/CLEA2026_10.pdf))
  - *Skill Profile: Scope-Aware Experience Reuse for Agent Skill Adaptation* — Xinyu Hou, Amela Fejza, Ruofei Lai, Pavlos Vougiouklis, Jeff Z. Pan (TTCL 2026)
- **Mechanism & Non-Goals:** Extension to `execution-grounded-skill-capsules`; keeps skill storage in Coglet's lightweight local store.

## Problem / Motivation

Isolated skill records miss higher-order relationships—many real tasks require *jointly* invoking a specific combination of tools, preconditions, and coglets (*HyperSkill*). Conversely, retrieving a skill outside its validated domain causes negative transfer (*Skill Profile*).

## Proposed Design

1. **Hypergraph Skill Edges (`HyperSkill`):**
   - Model each composite workflow as a hyperedge connecting `(precondition_atoms, required_coglets/tools, skill_capsule_ids, postcondition_atoms)` so retrieval surfaces coordinated skill bundles rather than single disconnected snippets.
2. **Explicit Skill Scope Profiles (`Skill Profile`):**
   - Attach a typed `scope_profile` (`adapter_kinds`, `required_capabilities`, `domain_tags`, `negative_exclusions`) to every skill capsule; reject skill injection whenever the current coglet/adapter context falls outside the declared scope.

## What Not to Take / Non-Goals

- External graph database servers (represent hyperedges as normalized SQLite tables).
- Unbounded automatic hypergraph expansion without execution-grounded verification.

## Implementation Notes (store and retrieval slice)

`coglet-fast-loop::hyperskill` is the relational store and retrieval half; it composes with, and does not duplicate, the guest-side scope gate in #768 and the capsule compiler in #764.

- Normalized SQLite layout (`SCHEMA_SQL`): capsule, capsule scope (one row per adapter kind, capability, domain tag or negative exclusion), edge, edge atoms (pre/postconditions), edge requirements (coglet/tool) and ordered edge members that pin a capsule revision. `Store::to_tables`/`from_tables` map onto the rows and re-validate every row on load.
- `Store::retrieve` returns coordinated bundles for wanted postconditions. Each edge is admitted atomically, so one out-of-scope member refuses the whole bundle with a typed reason. `Store::inject` applies the same scope gate to a single capsule.
- Edges must carry the digest of the verifying execution trace, so nothing grows automatically. A revised capsule makes edges that pin the old revision stale until they are re-verified.
- Not in this slice: wiring the store into the router's skill lookup (#768 owns that hook), the capsule compiler (#764), and inferring edges from traces.

## Acceptance Criteria

- [x] Unit tests (`cargo test -p coglet-fast-loop --test hyperskill`) verify multi-skill hyperedge retrieval returns coordinated skill bundles for composite tasks and blocks out-of-scope skills cleanly.

## Closeout (empirical)

Delivered, bounded: `coglets/fast-loop/src/skill_scope.rs` plus a minimal lookup/API hook in `routing.rs`. Scope profiles (`adapter_kinds`, `domain_tags`, `required_capabilities`, `negative_exclusions`, `preconditions`) gate the existing guest-local skill lookup (`Router::run`) and `Router::bundle` returns coordinated composite bundles (members before composites, deduplicated, DAG). Refusals are typed and atomic: missing capability/precondition, negative match, domain/adapter mismatch, stale/unverified revision, unknown/uninstalled member, cycle, node/edge/depth/work/output bounds. `Snapshot::replay` reproduces outcomes from input digests. Tests: `cargo test --locked -p coglet-fast-loop-reference --test skill_scope` (pure selector cases plus the exported `wake` path).

Not delivered: SQLite hyperedge tables (a bounded JSON catalog in the guest's `/code` is used instead), precondition/postcondition *inference* or verification (atoms are declared facts), automatic hypergraph growth or execution of composites, Factory capsule schema changes (catalog is a separate installed file), any authority grant.


---
status: shipped
priority: medium
issue: null
source: neurips-2026-cl-workshops-batch2
created: 2026-12-12
proposal_id: slaaat-lora-adapter-switching-as-tool
origin: neurips-2026-cl-workshops-batch2
subsystem: [inference, runtime, tools]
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

# SLAaaT: Switching Task-Specialized LoRA Adapters as an Explicit Capability Tool

## 0. Offer Brief

- **Target & Payoff:** Allow Cogents running on local/self-hosted inference backends to dynamically load specialized **LoRA adapters as explicit, capability-checked tool calls** (`SLAaaT`), matching Coglet's modular isolation philosophy at the model-weight layer.
- **Paper Sources (NeurIPS 2026):**
  - *Agents unlock new capabilities through Switching LoRA Adapters as a Tool (SLAaaT)* — Kenneth Ge (CL4FMAgents 2026)
- **Mechanism & Non-Goals:** Optional inference-adapter capability extension for local/vLLM/MLX backends; no dependency on proprietary APIs supporting LoRA hot-swap.

## Problem / Motivation

*SLAaaT* demonstrates that letting an agent explicitly select and switch lightweight LoRA adapters as a tool unlocks specialized capabilities continually without bloating the base model or causing catastrophic forgetting across domains. This mirrors Coglet's own architecture: a small general Router/Cogent delegating specialized work to modular, bounded components.

## Proposed Design

1. **Capability-Gated `switch_adapter` Tool Contract:**
   - Define an optional inference-adapter capability (`lora.switch:<adapter_id>`) backed by an allowlist of signed, hash-verified adapter bundles.
   - Record every adapter switch in the coglet journal with `adapter_sha`, `latency_ms`, and `step_id` so replays remain deterministic and auditable.
2. **Graceful Fallback:**
   - When running against cloud APIs without LoRA hot-swap, fall back cleanly to base-model prompting or scoped skill injection without breaking the coglet contract.

## What Not to Take / Non-Goals

- Allowing coglets to download or load unsigned adapters from arbitrary URLs.
- Making LoRA switching mandatory for standard cloud-LLM sessions.

## Acceptance Criteria

- [x] Mock inference-adapter tests verify allowlisted adapter switching logs deterministic journal entries, rejects unapproved adapter IDs, and falls back cleanly when unsupported.

## Shipped scope

`coglet_llm::adapter_switch` is an optional host-local mock tool, not a new
built-in ABI capability or router operation. The embedding host supplies current
exact `lora.switch:<adapter_id>` grants, a pinned Ed25519 publisher key, signed
bundle bytes, and trusted route policy. Signatures bind adapter IDs and SHA-256
hashes; the allowlist verifies actual bytes before admission. No URLs or real
weight loaders are supported.

Each mock session owns a dedicated SQLite FULL/WAL journal. Committed switch
receipts retain the adapter ID/hash, step ID, simulated latency and fallback flag.
Retries are idempotent, conflicting/old steps fail, and offline replay validates
receipts against the verified allowlist and pinned route. Mock inference derives
selection only from committed receipts; unsupported routes preserve the base
model and exact prompt without injecting skills. This does not wire switching
into guest ABI dispatch or claim real backend latency/weight-loading support.

Acceptance: `cargo test --locked -p coglet-llm --test adapter_switch`.

---
status: in-progress
priority: high
issue: 649
source: SkillCache (Ni et al., NVIDIA, NeurIPS 2026 AgenticOS Workshop, arXiv:2611.10022)
created: 2026-12-11
---

# Execution-grounded skill capsules (SkillCache) for FactoryCoglet trace compilation

- **Tracking issue:** [#649](https://github.com/softmax-universe/coglet/issues/649)
- **Reference:** *How Much Skill Orchestration Can LLM Agents Compile Away? Execution-Grounded Specialization for Token-Efficient Skill Use* (Jiayi Ni, Zac Wang, Alex Zhang, Zheng Liu, Roopa Prabhu — NVIDIA, NeurIPS 2026 AgenticOS Workshop, [arXiv:2611.10022](https://arxiv.org/abs/2611.10022))
- **Related ideas:** [Arc-style plan programs](arc-plan-programs.md) (#377), [MCP catalog budgets and skill ingest](mcpfs-catalog-budget-and-skill-ingest.md) (#513), companion CraftMax idea [`softmax-universe/craftmax#295`](https://github.com/softmax-universe/craftmax/issues/295).

## Problem / Motivation

Today a cogent has a wide gap between two execution speeds:

1. **Slow path:** invoking `llm.complete` to re-interpret and re-orchestrate a skill on every recurring event, or filing a `Ticket` with `FactoryCoglet` to author a full Wasm policy from prose.
2. **Fast path:** deterministic Wasm coglets running locally with zero LLM calls.

SkillCache demonstrates two results directly relevant to this gap:
- **Zero-shot compilation is brittle:** compiling a skill purely from natural-language instructions guesses runtime bindings and adapter observations, causing high recovery cost.
- **One-trace execution-grounded specialization works and transfers across models:** compiling a completed invocation trace into a **parameterized capsule** (executable regions + residual natural-language instructions + source-skill fallback) cuts token traffic by ~74–81% while preserving task performance, and capsules compiled from a frontier model transfer cleanly to smaller/open-weight executors.

`coglet` already produces deterministic frozen traces (`coglet run`, `tail_log`, `coglet replay`), enforces capability grants at adapters, and ships skills via signed `manage.patch` into `/code/skills/`.

## Proposed Design

Add a **trace-to-capsule compilation target** in the Code Optimizer → `FactoryCoglet` → `/code/skills/` loop:

1. **Trace-grounded compilation (Optimizer + `FactoryCoglet`):**
   - Accept one (or 2–3 consolidated) verified archived traces from a completed LLM-orchestrated skill run rather than compiling zero-shot from a `FeatureRequest` alone.
   - Extract the deterministic tool/action spans into typed executable regions with **parameter slots** (symbolic/relative bindings rather than hardcoded literals) and explicit **precondition/postcondition guards**.
2. **Capsule artifact shape in `/code/skills/`:**
   - Bundle: (a) deterministic executable regions (e.g., an `arc`-style pure-step plan AST or R3-checked Wasm module), (b) typed parameter schema, (c) explicit `llm.complete` **residual escape hatches** for steps that require judgment or recover from a tripped guard, and (d) a content-addressed pointer to the original source skill as fallback.
   - Advance purely on `action.outcome` / ticks so `coglet replay` reproduces every byte deterministically.
3. **Cross-model edge deployment:**
   - Compile capsules once in hosted `FactoryCoglet` (CAOS) using a frontier model; deploy via signed `manage.patch` (with probation and rollback) to edge/local coglets that run deterministic regions with zero LLM calls and route only residual branches to a smaller/cheaper model.
4. **Strict sandbox & promotion boundary:**
   - Leaf coglets **never** self-patch or inline-cache synthesized scripts. Compilation happens strictly in the Optimizer/`FactoryCoglet` and enters `/code/skills/` only through the existing signed `ManagePort` (`fd 3 : stdpatch`) admission and verification path.

## What Not to Take / Non-Goals

- Inline self-caching or live script `eval` inside leaf coglets (SkillCache's harness-side cache does not fit `coglet`'s non-self-patching guest boundary).
- Breaking changes to the frozen Wasm ABI or wire protocol (`llm.complete` / `llm.reply` and `manage.patch` remain unchanged).
- Replacing `FactoryCoglet`'s full Wasm build pipeline for complex stateful policies; capsules are a lightweight intermediate compiler target.

## Shipped so far

- `sdk/guest-rust/src/skill_capsule.rs` (offline, grounded compile with guards and residuals; `sdk/guest-rust/tests/skill_capsule.rs`) and signed trace-to-capsule promotion in `coglets/factory` (`capsule_promotion.rs`).
- `sdk/surface-rust/tests/skill_capsule_fallback.rs` drives `Capsule::trial` through a recording host boundary and proves, at the trial/host-effect level: the warm `Completed` path emits zero model (`Llm`) calls and a byte-identical call sequence and digest across two runs; each `FallbackReason` (`MissingOutcome`, `Unsuccessful`, `Guard`) and a residual `instruction` produce exactly one handoff as the last host observation, with no further capsule calls, no `/data` write, and only declared operations emitted (a recording for an undeclared operation is refused as `Error::Evidence`).
- `sdk/guest-rust/tests/capsule_guest` is an opt-in reference guest that dispatches a `SkillCapsule` region by region, advancing on `action.outcome`. `crates/coglet-cli/tests/skill_capsule.rs` runs it as Wasm through `Runtime::step` and re-executes each trace with `coglet replay` to the same per-step state hashes. The warm path stages no model request; a tripped precondition or postcondition, a failed action or an ungranted region stages exactly one `llm.complete` naming the pinned source skill, with no further capsule actions. Grants are the step's runtime grant list: no surface adapter session or live provider runs.
- Still open: the cross-model >= 50% token/call reduction benchmark.

## Acceptance Criteria

- [x] Capsule schema + pure-step executor test: a compiled capsule with deterministic regions, guard checks, and a residual `llm.complete` branch replays deterministically to the same state hash via `coglet replay` with zero model calls on the warm deterministic path. (`crates/coglet-cli/tests/skill_capsule.rs`)
- [x] Guard-trip & fallback test: when a runtime observation violates a region precondition, execution hands off cleanly to the residual `llm.complete` step (or falls back to the pinned source skill) without corrupting coglet `/data` state or bypassing adapter grants. (`crates/coglet-cli/tests/skill_capsule.rs`)
- [x] Trace-to-capsule promotion test: `FactoryCoglet` compiles a recorded multi-step trace into a parameterized capsule delivered via signed `manage.patch` into `/code/skills/`, and rejects unsigned or unparameterized/out-of-grant capsules fail-closed. (`coglets/factory/host/src/promotion.rs`, `coglets/factory/tests/capsule_promotion.rs`; staging is unsigned and pure, the manager signs, admission verifies signature, parameterization and grant before `Patch::prepare`.)
- [ ] Cross-model efficiency benchmark: warm capsule replay on a smaller/cheaper executor model reduces LLM calls and token usage by >= 50% vs. uncompiled skill execution on at least one multi-step reference coglet without regressing task completion.

---
status: shipped
priority: high
issue: 656
source: WTB (arXiv:2609.08472), Authority Lifecycle, Recoverability & Verifier Strength (arXiv:2610.27465), AC-Saga, CHARON, Source Severance, VerifierContractBench (NeurIPS 2026 AgenticOS)
created: 2026-12-11
---

# Execution-bound ManagePort, authority lifecycle, AC-Saga, and recoverability gates

- **Tracking issue:** [#656](https://github.com/softmax-universe/coglet/issues/656)
- **References:**
  - *Beyond Agent Harnesses: Cross-Substrate Authority for Multi-Agent Systems (WTB)* — Yang Li, Zongsi Xu, Sergey Volkov, Hai Liu, et al. ([arXiv:2609.08472](https://arxiv.org/abs/2609.08472))
  - *An Authority Lifecycle for Self-Modifying Embodied Agents* — Utkarsh Maurya (NeurIPS 2026 AgenticOS; [`volnlabs/axiomos`](https://github.com/volnlabs/axiomos))
  - *Recoverability and Verifier Strength: Two Measured Preconditions for Unattended Agent Self-Improvement* — De Wang, Peng Qi ([arXiv:2610.27465](https://arxiv.org/abs/2610.27465))
  - *Recoverability-Conditioned Concurrency Control (AC-Saga)* — Kunal Jadhav, Siddhesh More (NeurIPS 2026 AgenticOS Spotlight)
  - *Independent State for Action Admission in AgenticOS (CHARON)* — Anna Giannakou (NeurIPS 2026 AgenticOS)
  - *An Agent Can Move and Still Not Be Portable* — Tomas Laurenzo (NeurIPS 2026 AgenticOS)
  - *VerifierContractBench: Auditable Verifier Evolution for Agentic Systems* — Lakshya Narula, et al. ([OpenReview](https://openreview.net/forum?id=WuZnubsLcv))
- **Related docs:** [`ManagePort`](../cogent-design/coglets-and-runtime.md#manage-port), [`FactoryCoglet`](../cogent-design/cognitive-architecture.md#factorycoglet), [Execution-grounded skill capsules](execution-grounded-skill-capsules.md) (#649), [Router intercept layer & boundary-durable recovery](moca-intercept-recovery-and-egress.md) (#653).

## Problem / Motivation

`ManagePort` (`patch`, `pause`, `step`, `read_state`, `tail_log`) already carries `base`, `revision`, `generation`, and `signature`, and separates `FactoryCoglet` builds from `Optimizer` patch application. However, self-modifying and multi-substrate workflows expose five subtle failure modes across `ManagePort`, `FactoryCoglet`, `Optimizer`, and CAOS cold-path replays:

1. **Cross-substrate TOCTOU & stale authority:** *WTB* shows approvals decoupled from exact execution state miss force-pushes, identical-byte reversions, and revoke-and-regrant cycles; *Authority Lifecycle* shows permissions must be re-checked across **proposal, activation, execution, resource, and effect** so superseded code loses control on update/rollback.
2. **Silent gate collapse & unrecoverable live edits:** *Recoverability & Verifier Strength* proves unattended self-improvement requires immutable prior copies ($g(\iota)=0$) AND verifier sensitivity $\sigma(v) \ge \sigma_{\min}$. In production, a small LLM judge silently collapsed to returning `0.250` with zero variance across 40 runs in 9/37 configs (0 raised errors), while bad live edits caused a 17% unrecoverable blast radius $\beta$. *VerifierContractBench* further shows every meta-agent-edited verifier introduced safety regressions (`NUCR` = 5.52–8.96%).
3. **Stale self-reported preconditions & ad-hoc rollbacks:** *CHARON* proves security checks reading the agent's own cached context inherit staleness/poisoning; *AC-Saga* proves multi-second LLM delays break naive locks unless ops are classified by *compensability* and *exposure* with deterministic log-based inverses.
4. **Covert origin tethering:** *Source Severance* shows checkpoints/migrations carrying origin resource handles appear portable locally while failing once detached from the origin host.

## Proposed Design

1. **5-Stage Authority Split & Execution-Bound `Admit(b, S)` (`ManagePort` + `Optimizer`):**
   - Separate **proposal** (`FactoryCoglet`), **activation** (`Optimizer` patch staging), **execution** (`coglet-gate` / admission), **resource** (`Grants`), and **effect** (`ManagePort` commit).
   - Bind approvals via `Admit(b, S)` to `(contributor_receipt, base_revision, permission_generation, unconsumed_approval)` and consume atomically on `ManagePort::patch` so identical-byte reversions or revoke-and-regrant cycles cannot replay prior approvals.
2. **Immutable $g=0$ Snapshots & "Delete the Signal" Gate Canaries (`ManagePort` + `FactoryCoglet`):**
   - Retain an immutable prior `/code` + `/data` tree snapshot ($g(\iota)=0$) on every `ManagePort` transition rather than regenerating undos.
   - Run periodic **"delete the signal" canary probes** (stripping passing evidence from calibration cases) on `FactoryCoglet`/`Optimizer` judges to ensure $\sigma(v) \ge \sigma_{\min}$ and fail closed on silent gate collapse; pair verifier edits with a frozen golden-rejection lock (`NUCR == 0`).
3. **CHARON Independent Admission & AC-Saga Deterministic Compensation:**
   - Re-verify live authoritative `/code` tree hashes and `/data` state independently inside the host/router admission boundary at effect time—never trusting guest-reported observations.
   - Tag `ManagePort` / adapter mutations by *compensability* and *exposure*; serialize at the first irreversible boundary and run **deterministic log-based compensation** (zero LLM calls on rollback).
4. **Source-Severance Cold-Path Tests (CAOS + Wasm Migrations):**
   - Add CI/conformance tests executing restored CAOS cold-path replays and migrated Wasm coglets with all origin handles/network paths severed, failing closed on hidden host tethering.

## What Not to Take / Non-Goals

- **Hardware WCET / eBPF interlocks:** Software-level 5-stage `ManagePort` + Wasm/R3 capability checks suffice without kernel eBPF dependencies.
- **Tabular Q-learning concurrency policies:** Start with deterministic AC-Saga exposure barriers and log-based inverses before considering learned contention schedulers.
- **Breaking `spec-v0` guest ABI:** Execution binding, $g=0$ retention, and CHARON checks live in host/router/`ManagePort` layers.

## Acceptance Criteria

- [x] **Execution-bound `Admit(b, S)` test** (`crates/coglet-proto/tests/manage_admit.rs`, #776): `ManagePort::patch` rejects replayed, superseded, identical-byte-reverted, and revoke-and-regranted approvals fail-closed, consuming each `Admit(b, S)` grant exactly once.
- [x] **Recoverability & silent-collapse canary test** (`crates/coglet-proto/tests/manage_canary.rs`; `manage_canary::{CanaryFixture, finish_unattended, rollback_to_g0}`): Deleting passing evidence from a calibration fixture triggers the canary alarm ($\sigma(v) < \sigma_{\min}$) and blocks unattended `Optimizer` promotion, while any failed probation rolls back deterministically to the immutable $g=0$ snapshot with zero LLM calls (`AC-Saga`).
- [x] **CHARON independent admission test** (`crates/coglet-proto/tests/manage_charon.rs::{out_of_band_data_mutation_rejects_stale_patch, out_of_band_code_mutation_rejects_stale_patch, unchanged_state_admits}`): Opt-in host-owned `manage_charon::ManageCharon` re-hashes authoritative `/code` and compares the full `/data` tree under one exclusive borrow before patch effects; out-of-band mutations reject stale actions without advancing the watermark or overwriting live storage. This in-memory boundary composes execution-bound approvals and canary/rollback; existing durable receivers are unchanged and must load/persist under their own writer transaction.
- [x] **Source-severance replay test** (`crates/coglet-runtime/tests/source_severance.rs`: `severed_replay_matches_control_state_hash`, `required_external_handle_fails_closed`): Recorded cold-path replay re-executes the pinned fixture Engine in a fresh process after deleting the origin filesystem and closing its socket endpoint, matching every control state hash. A deliberately tethered Engine aborts with typed `unavailable` / `external_handle_required`, rolling back tentative writes and refusing the successful trace. This uses the public fixture Engine seam, like `crash_boundary_injection`; it does not claim native Wasm migration or deployed CAOS qualification.

# Design Doc: Borrowing Loopy 3 Cognitive & Policy-Loop Mechanisms for `coglet`

- **Date:** 2026-12-02
- **Status:** Proposed / Ready for incremental implementation
- **Origin Conversation:** [`conversation://8d38afeb-51bb-4a60-ad2b-7f9318cfd86c`](conversation://8d38afeb-51bb-4a60-ad2b-7f9318cfd86c)
- **Reference Repository:** `Softmax-Universe/loopy` @ `8f7c0471b821f613eea157a5ded1129fd0cee045` (local mirror on `hermes-hub`: `/home/ubuntu/code/loopy`)
- **Related `coglet` Docs:**
  - `docs/cogent-design/cognitive-architecture.md`
  - `docs/cogent-design/coglets-and-runtime.md`
  - `docs/plans/2026-12-01-unified-north-star-2week-plan.md`
  - `docs/adr/0005-policy-promotion-tickets.md`, `0019-m3-policy-freeze.md`, `0031-manage-port-and-filesystem-patches.md`, `0048-scoped-memory-query-boundary.md`, `0049-softmax-mac-companion-adapters.md`

---

## 1. Motivation & Core Thesis

`coglet` and `Softmax-Universe/loopy` are architectural mirror images:

- **`coglet`** has a battle-hardened **execution, determinism, and trust substrate**: WAMR/Wasmtime metering, publish-time R3 float canonicalization, transactional WAL/fenced recovery, committed-outbox LLM driver, iroh peering with authority intersection (`ADR-0046`), and sole-Store privacy custody (`ADR-0048`).
- **Where `coglet` is currently thin:** its cognitive and self-improvement layer is mostly stubs or prose:
  - `coglets/fast-loop/` is a 3-line README placeholder.
  - `crates/coglet-gate/src/lib.rs` is an empty 1-line stub.
  - `OptimizerCoglet` exists only in prose (`docs/cogent-design/cognitive-architecture.md`), and *"who files tickets & applies patches"* is explicitly unsettled.
  - `/data/inbox.jsonl` is append-only with a hard 1 MiB ceiling and no compaction/rotation; `sdk/memory` caps at 2,048 exact-match records with no consolidation.
- **`loopy`** is lighter on multi-tenant peering/privacy/Wasm-WAL, but has concrete, Rust-typed, empirically tested implementations of the exact missing layer: fast/slow policy separation with instant offline rollback, zero-LLM stall detection → bounded scanner → spend-capped orchestrator, pre-commit policy predictions & offline rehearsal, metacognitive self-watch, bounded sleep consolidation, compile-time structural drift guards, and a `< 5 ms` pure-Rust `ClosedJaxpr` neural VM running inside Wasm and iOS C-FFI.

This document specifies **seven concrete, independently shippable slices** to port the best of `loopy` into `coglet` without weakening any `coglet` invariant (determinism, WAL fencing, `ADR-0046` peering, or `ADR-0048` privacy).

---

## 2. Explicit Non-Goals & Empirical Lessons from Loopy

1. **Do NOT import Limbic drives (`Novelty`/`Agency`/`Connection`) as a core runtime primitive.** Autonomous novelty-seeking is for game/world exploration (`crates/limbic`), not general-purpose or household cogents. Borrow only Superego's bounded goal terms and stalled-goal backoff (`D180`, `D198`) where needed.
2. **Do NOT regress `coglet`'s trust/peering/privacy substrate.** Loopy's `loopy_arc` worlds still run device and backend in-process. All borrowed components must respect `coglet`'s Wasm sandbox, `ADR-0046` authority intersection, and `ADR-0048` taint custody.
3. **Hard-enforce what Loopy left optional (`loopy/README.md:18-20`).** Across 42 WoW turns, Loopy's coding-agent Factory saved **0 rehearsals** and ignored `progress.md` rejection feedback in 5/5 inspected turns because rehearsal and prediction tools were optional workspace scripts. In `coglet-gate`, **`prediction.json`, replay, and rehearsal must be mandatory programmatic gate preconditions** — a candidate patch cannot be promoted or installed without passing them.

---

## 3. Architectural Slices & Implementation Plan

### Slice 1: `PolicyState` vs. `SurfaceState`, Mandatory `ExpectedResult` & `Surprise` Escalation (`sdk/fast-loop`, `coglets/fast-loop`)

- **Loopy reference:**
  - `crates/surface/src/lib.rs:78-172` (`PolicyState`, `SurfaceState`, `install`, `rollback`, `Newest` counters)
  - `crates/contract/src/lib.rs:341-351, 464-550` (`ActionSpec` requiring `ExpectedResult`, `PolicyUpdate`, `LogosRequired`)
  - `STRUCTURE.md` invariants `S8`, `S9`, `S10`, `S11`, `S21`, `S22`, `S34`.
- **Target in `coglet`:** `sdk/fast-loop/src/` and `coglets/fast-loop/`.
- **Design:**
  1. **Strict state split in `sdk/fast-loop`:**
     - `PolicyState<P>`: `{ current: Option<VersionedPolicy<P>>, previous: Option<VersionedPolicy<P>> }`. Mutated **only** via `install(accepted_patch)` (which shifts `current -> previous`) or `rollback()` (instant offline swap back to `previous`, no hub round-trip required).
     - `SurfaceState`: Ephemeral per-step tracking (`last_sensed`, `last_action`, `last_expected`, `last_surprise`, `surprises_in_a_row`, `same_action_in_a_row`, `steps_since_slow_path`, `set_aside_ids`, optional recurrent neural carries).
  2. **Mandatory `ExpectedResult` + `Surprise` invariant:**
     - Every fast-path action emitted by `Controller::fast_step` must carry an `ExpectedResult` (typed predicate or observation hash/property check evaluated on the next step).
     - On next step, verify the prior action's `ExpectedResult`. If verification fails (`Surprise`), record `last_surprise`, **forbid repeating the same action**, and immediately escalate to the slow path (`llm.complete` / router escalation).
     - Support an offline rollback threshold (`OFFLINE_ROLLBACK_SURPRISE_LIMIT`) when the slow path / hub is unreachable.
  3. **Abstain-by-default lists:**
     - Add `slow_required: Vec<ActionKind>` (Loopy's `LogosRequired`, `S11`) and `set_aside: Vec<RuleId>` (Loopy's `SetAsideStatements`, `S34`) to `FastLoop`. Matching actions/rules unconditionally abstain and escalate.
  4. **Real `coglets/fast-loop/` Wasm binary:**
     - Replace the 3-line `coglets/fast-loop/README.md` stub with a runnable Rust→Wasm `fast-loop` coglet implementing the above contract over `/data/policy-state.json`, `/data/surface-state.json`, and `/data/inbox.jsonl`, with deterministic replay tests under `coglet-runtime` / `sim/`.
- **Acceptance criteria:**
  - Unit + WAMR/Wasmtime deterministic replay tests proving: (a) fast action with verified `ExpectedResult` executes with 0 LLM calls, (b) unverified action triggers `Surprise` and never repeats, (c) `slow_required` and `set_aside` force abstention, (d) `rollback()` restores `previous` policy cleanly offline.

---

### Slice 2: Pre-Promotion Gate (`crates/coglet-gate`) — `prediction.json`, Formal Statement Checks & Instrumented Rehearsal

- **Loopy reference:**
  - `0001-trying-a-policy-before-it-acts.md`
  - `semantic-representation.schema.json` (`reading`, `fact`, `rule`, `tryPrediction`)
  - `implementations/src/statement_checks/` and `implementations/src/arc/rehearsal.rs`
  - `README.md:18-20` (empirical adoption lesson).
- **Target in `coglet`:** `crates/coglet-gate/src/` (currently 1-line empty stub) + integration with `crates/coglet-hub/src/kernel/promotion.rs` and `crates/coglet-trace/`.
- **Design:**
  1. **Typed Formal Statements (`statements.rs`):**
     - Define deterministic, float-free CBOR/JSON-compatible `Statement` types mirroring Loopy's `reading` (binds semantic field to JSON Pointer in observation), `fact` (typed value + provenance), and `rule` (`start`, `when`, `expect`, `within_steps`, `unless_changed`).
     - Implement a pure-Rust plain-code scorer (`score_statements(rules, trace_slice) -> StatementScorecard`) with zero LLM calls.
  2. **Mandatory Pre-Commit `TryPrediction` (`prediction.rs`):**
     - Any candidate policy patch or promotion ticket submitted to `coglet-gate` **must** include a `TryPrediction { policy_version, expect, within_steps, max_surprise_rate }`.
     - `Gate::admit_candidate` **hard-rejects** submissions missing a valid `TryPrediction` or missing rehearsal evidence (enforcing the Loopy WoW lesson in code).
     - Track `TryPrediction` evaluation durably across daemon restarts (`score_live_try(prediction, trace) -> TryResult { Passed | Failed | Inconclusive }`), emitting a `RollbackRequest` automatically on `Failed`.
  3. **Instrumented Offline Rehearsal (`rehearsal.rs`):**
     - Run candidate Wasm coglet via `coglet-runtime` replay over a corpus of recorded `coglet-trace` episodes before live promotion.
     - Instrument observation reads to flag missing/unknown fields, unexpected traps, step-budget regressions, or `ExpectedResult` mismatches.
     - Return a structured `GateVerdict { Approved(Attestation) | Rejected(Vec<GateFailure>) }` that `coglet-hub::kernel::promotion` requires before flipping a policy live.
- **Acceptance criteria:**
  - `crates/coglet-gate` compiles and passes unit + integration tests covering: missing-prediction rejection, formal rule pass/fail scoring, replay rehearsal catching a broken candidate Wasm module, and automatic rollback recommendation when a live `TryPrediction` fails.

---

### Slice 3: Zero-LLM Stall Detector → Bounded Scanner → Spend-Capped Orchestrator (`crates/coglet-optimizer`)

- **Loopy reference:**
  - `crates/factory/src/stall.rs:17-120` (`StepSeen`, `Lines`, `StallDetector`, `MOST_TOWARD = 12`)
  - `crates/factory/src/scanner.rs:18-78` (`Slice`, `ScannerVerdict::{Nothing, ChangePolicy, ChangeLines, NotAgain, LookFurther}`)
  - `crates/factory/src/orchestrator.rs:12-156` (`Asker`, `Urgency`, `Ruling::{Start, Covered, Merged, Preempted, CapReached}`, 60s preemption window, dollar spend caps).
- **Target in `coglet`:** New crate `crates/coglet-optimizer/` (or module in `crates/coglet-hub` + `coglets/factory` integration), wired to `crates/coglet-llm` spend `Ledger`.
- **Design:**
  1. **Zero-LLM `StallDetector` (`stall.rs`):**
     - Consumes compact `StepSeen { situation_hash: u64, action_hash: u64, verified: bool, progress: bool, goal_id }` summaries from the trace stream.
     - Evaluates configurable `StallThresholds` (`same_situation`, `same_action_in_same_situation`, `not_verified_in_a_row`, `not_verified_of_newest`, `steps_without_progress`) per active goal (bounded to `MAX_GOALS = 12`).
     - Zero LLM calls; runs deterministically on every committed step.
  2. **Bounded `Scanner` (`scanner.rs`):**
     - Triggered only when `StallDetector` fires; receives a strictly bounded trace `Slice`.
     - Returns a typed `ScannerVerdict`: `Nothing`, `ChangePolicy(brief)`, `ChangeThresholds(new_lines)`, `Cooldown(steps)` (clamped `[20, MAX_COOLDOWN]`), or `Escalate(reason)`.
  3. **Single `Orchestrator` (`orchestrator.rs`):**
     - Explicitly resolves `docs/cogent-design/cognitive-architecture.md`'s open ownership question: **only the Orchestrator schedules Factory/Optimizer turns**, arbitrating requests from typed `Asker`s (`Scanner`, `Metacognition`, `EpisodeEnd`, `Review`, `Sleep`, `Operator`, `Gate`).
     - Two urgency lanes (`Deferred` vs `StalledNow`), deduplication (`Covered`), waiting-brief merge, `< 60s` preemption of lower-urgency runs, and hard integration with `coglet-llm`'s micro-unit spend `Ledger` (`Ruling::CapReached`).
- **Acceptance criteria:**
  - Deterministic unit tests covering every stall condition, cooldown clamping, deduplication/merging/preemption, and spend-cap enforcement.

---

### Slice 4: Metacognitive Self-Watch (`doing_and_why`) & `SetAsideStatements`

- **Loopy reference:**
  - `ARCHITECTURE.md` §24 (`D212`–`D219`), `implementations/src/doing_and_why.rs`, `implementations/src/serving.rs`, `S34`.
- **Target in `coglet`:** `crates/coglet-optimizer/src/metacog.rs` + `SetAsideStatements` wire envelope in `crates/coglet-types`.
- **Design:**
  1. Periodic background check (configurable cadence, e.g., every N steps or 20s) inspects the last 60 steps against active goal/strategy and produces `Serving { Serves | DoesNotServe | CannotTell }`, cross-checked against plain-code progress counters (so an optimistic LLM cannot claim `Serves` when progress counters are flat).
  2. After `3` consecutive `DoesNotServe` verdicts, escalate to a wider-window slow-model review (`look_wider`, up to 240 sampled steps) which may emit:
     - a Factory/Optimizer turn request to the `Orchestrator`,
     - a `RollbackRequest` (reinstalling `PolicyState.previous`), or
     - a `SetAsideStatements` message disabling up to `4` suspect policy rules/habits immediately (forcing `fast-loop` abstention without waiting for a full recompile).
- **Acceptance criteria:**
  - Tests verifying plain-code progress override of optimistic `Serves`, 3-strike escalation to `look_wider`, and immediate `SetAside` abstention in `sdk/fast-loop`.

---

### Slice 5: Bounded Sleep Consolidation & Inbox/Context Decay (`coglets/memory`, `sdk/memory`, `sdk/fast-loop`)

- **Loopy reference:**
  - `crates/factory/src/sleep.rs:28-120` (`S32`), `ARCHITECTURE.md` §20 & §23 (`D208`–`D209`).
- **Target in `coglet`:** `sdk/memory/`, `coglets/memory/`, and `coglet-runtime` inbox rotation/compaction.
- **Design:**
  1. **Inbox compaction & cursoring (fixes the 1 MiB cliff):**
     - Add a runtime-managed checkpoint/compact operation on `/data/inbox.jsonl` (between steps via `manage.*` or host commit hook) so acknowledged entries are archived to `coglet-trace` and truncated cleanly instead of failing closed permanently at 1 MiB.
  2. **Bounded Sleep Consolidation (`sleep.rs`):**
     - Background consolidation runs on an immutable trace/memory `Cut` snapshot while live coglets keep running.
     - Hard budgets enforced in code: `MAX_KEPT_BYTES = 2 MiB`, `MAX_ACCOUNT_CHARS = 12,000`, `MIN_STEPS_BETWEEN = 200`, `MAX_STEPS_BETWEEN = 20,000`, `MAX_ASKS = 3`.
     - Outputs a compact `Account` + at most 3 typed asks to the `Orchestrator`; **cannot directly mutate policy** and **must preserve `ADR-0048` source-owner taint unions** (never merging distinct privacy scopes into a single untainted account).
  3. **Hard context-decay caps:**
     - Enforce explicit byte/char ceilings on static prompt summaries, compiled policy bundles, and TTL expiry on ephemeral conversational lines (`1h`/`3h`) in `sdk/fast-loop` and `coglets/memory`.
- **Acceptance criteria:**
  - Tests proving `/data/inbox.jsonl` survives >1 MiB cumulative throughput via compaction without losing unread wake custody, Sleep respects byte/char/ask budgets and `ADR-0048` scope boundaries, and expired ephemeral lines drop cleanly.

---

### Slice 6: Compile-Time Structural Drift Guard & Sealed Message Envelopes

- **Loopy reference:**
  - `scripts/check_structure.py:25-80` (`ALLOWED_DEPS`, `MESSAGE_RIGHTS`)
  - `crates/contract/src/message.rs:12-26` (1-sealer / 1-opener sealed envelopes).
- **Target in `coglet`:** `scripts/check_structure.py` (wired into CI `docs` or `rust` check) + `crates/coglet-types/src/sealed.rs`.
- **Design:**
  1. Encode `coglet`'s workspace crate dependency DAG in `scripts/check_structure.py` (e.g., guest SDKs and engine crates cannot depend on `coglet-hub` or `coglet-llm`; `coglet-gate` cannot mutate live runtime state directly; `coglet-optimizer` cannot bypass `coglet-gate` to install policies).
  2. Introduce typed sealed envelopes for high-privilege control messages (`AcceptedPolicyPatch`, `RollbackRequest`, `SetAsideStatements`, `GateAttestation`) so only the designated authority crate can construct/seal them.
- **Acceptance criteria:**
  - `python3 scripts/check_structure.py` passes on `main` and fails in a negative test when an illegal dependency or unauthorized sealer is introduced.

---

### Slice 7: Pure-Rust `ClosedJaxpr` Micro-Brane VM (`crates/coglet-brane`)

- **Loopy reference:**
  - `environments/browser_extension/src/brane_vm.rs:20-65`, `environments/glasses/src/brane_vm.rs`
  - `DECISIONS.md` `D223`–`D225`, `D234`–`D235`.
- **Target in `coglet`:** New `#![no_std]`-friendly / Wasm-compatible crate `crates/coglet-brane/`.
- **Design:**
  1. Port Loopy's pure-Rust flattened `T=1` `ClosedJaxpr` evaluator + fp16/f32 weight loader (using deterministic arithmetic compatible with `coglet-transform` R3 canonicalization, zero Python/XLA, zero threads).
  2. Expose a clean `BranePolicy::step(&self, input, carry) -> (logits, next_carry)` API that `coglets/fast-loop` can embed inside a Wasm coglet (`< 5 ms` per step), storing `carry` in `SurfaceState`.
  3. Ship a reference micro-brane benchmark + determinism test verifying bit-identical outputs across WAMR and Wasmtime.
- **Acceptance criteria:**
  - `crates/coglet-brane` builds for both native and `wasm32-unknown-unknown` / `wasm32-wasip1`, passes R3 transform admission, and produces bit-identical outputs across native, WAMR, and Wasmtime in `< 5 ms`.

---

## 4. Recommended Build Order (Maximizing Parallelism & Steel-Thread Safety)

All slices are designed to stay **off the critical path** of the 2026-12-02 Steel-Thread `Softmax.app` E2E milestone while directly filling the stubs that come next:

1. **Wave A (Immediate, zero blocking deps — can run in parallel):**
   - **Slice 1** (`sdk/fast-loop` + `coglets/fast-loop` PolicyState/SurfaceState/ExpectedResult/Surprise/rollback)
   - **Slice 2** (`crates/coglet-gate` `prediction.json` + formal statement checks + rehearsal)
   - **Slice 3** (`crates/coglet-optimizer` `stall.rs` + `scanner.rs` + `orchestrator.rs`)
   - **Slice 6** (`scripts/check_structure.py` + sealed control envelopes)
2. **Wave B (Builds on Wave A):**
   - **Slice 4** (Metacognitive self-watch + `SetAsideStatements` wired into `fast-loop` and `coglet-optimizer`)
   - **Slice 5** (Inbox compaction + bounded Sleep consolidation with `ADR-0048` scope preservation)
   - **Slice 7** (`crates/coglet-brane` pure-Rust `ClosedJaxpr` VM for Wasm `fast-loop`)

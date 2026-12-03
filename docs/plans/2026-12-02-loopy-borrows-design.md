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

---

## 5. Second-Pass Additions (Zero-LLM Diagnostics, Gate Hardening, Neural Hot-Swap, Adapters & Empirical Guards)

Recorded from a deeper second-pass mine of `Softmax-Universe/loopy` @ `8f7c047` ([`conversation://8d38afeb-51bb-4a60-ad2b-7f9318cfd86c`](conversation://8d38afeb-51bb-4a60-ad2b-7f9318cfd86c)). These fold directly into Slices 1–7 and `apps/softmax-mac` / `apps/visualizer`:

### 5.1 Zero-LLM Diagnostics & Failure Guards (Slices 1 & 3)
- **Exact + command-kind failure gate with `A138` asymmetric ban (`crates/superego/src/tried.rs:28-196`):** Track failures per `(situation, exact_action)` *and* `(situation, action_kind)` to stop LLM argument-tweaking loops (`bounce 3.42`, `bounce 3.14`). Ban a command *kind* after 3 consecutive failures **only if `verified == 0`** in that situation (never ban a tool family that has worked there before). Also flag a stall if the slow path is called `6` times in `600` steps in the same situation *even when every step verified*.
- **Vacuous-postcondition & differential causal profiler (`crates/factory/src/led_to.rs:114-177`):** Evaluate each command's `ExpectedResult` against *other* commands' steps; if `met_elsewhere >= 50%`, flag the postcondition as vacuous (*"met whatever is done"*) and emit a differential fact-movement table (`rate_after_this - rate_after_others`).
- **Geometric oscillation ("Undone") detector + sliding-window surprises (`crates/factory/src/stall.rs:125-133, 357-438`):** Track numeric facts targeted by `ExpectedResult` and fire when Euclidean path length `moved >= 10 * net_displacement` over 60 steps (catching verified actions that undo each other). Add sliding-window surprises (`20` of newest `40`), bounded per-key false-alarm holds (`1..=2000` steps, cleared on policy update), and cross-episode stall carry (`carry()`).
- **Zero-LLM perceptual blind-spot detector & ring-buffered Explorer (`crates/factory/src/surveyor.rs:1-190`, `crates/surface/src/lib.rs:457-493`):** Group `(sensed_fp, action)` → distinct coarse outcomes to prove a hidden state variable is missing from observations, self-throttling by doubling thresholds on `Nothing`. Pair with a ring-buffered background `Explorer` recording `available` vs `sensed` side-by-side (never entering live LLM context).
- **Two-sided `not_expected` invariants + last-change-wins verification (`crates/surface/src/lib.rs:222-314`):** Policy-wide `not_expected` invariants catch *"operation succeeded, patient died"* (still marking `Surprise` unless the action's own `ExpectedResult` explicitly named that target). Evaluate `holds()` with last-change-wins and directional `Rises`/`Falls` separate from `ChangesAt`.

### 5.2 Gate, Capability Tokens & Goal Scheduling (Slices 2, 3, 4 & 6)
- **Perturbation-based semantic-executable agreement check (`S20`, `factory/WORKSPACE.md:49-62`):** Before install, perturb each declared input field one at a time on synthetic captures and assert the policy output changes for *every* declared field and *no* undeclared field, and abstains on empty input.
- **JS `Proxy` read-barrier for counterfactual rehearsal (`implementations/src/arc/rehearsal.rs:1-140`, `trace.js:1-104`):** Wrap predicted state in a `Proxy` that throws `missing evidence at <pointer>` if the policy reads any unmodeled field, and assert tracing did not alter the ordinary decision.
- **Unforgeable `Fulfilled` token & version-guarded rollback (`crates/superego/src/lib.rs:76-168`, `crates/surface/src/lib.rs:414-418`):** Use a private zero-sized `Fulfilled` capability token (with `compile_fail` doctest) so only completion-check can mark fulfillment; unconditionally refuse `FactoryAction` on `logos_required`; require `rollback_on(req)` to check `current.version == req.undo` so delayed async rollbacks never clobber newer policies.
- **300-step goal terms, exponential backoff & non-slotting sub-goals (`crates/superego/src/goals.rs:48-334`):** Hold top goal for 300-step terms (preventing thrashing), back off zero-progress terms exponentially (`1 << (times-1)`, cap 32, persisted across restarts), let `SubGoalNow` take no ordering slot while crediting its parent goal's progress, and separate policy-reload counter resets from real progress.
- **Falsifiable strategy contracts + efficiency regression (`crates/factory/src/strategy.rs:1-196`, `pace.rs:1-41`):** Bind each strategy to `Test { count, rises_by, within_steps }` whose clock pauses while other goals hold the term; use `pace.rs` to flag LLM-call increases or `>= 2` & `> 5%` step regressions against best prior fulfilled runs.
- **`ForLogos` version-stamped prompt memory & mandatory `StatementId` (`implementations/src/for_logos.rs:1-123`, `crates/superego/src/set_aside.rs:19-98`):** Track birth policy version on every injected heuristic, pack newest-first up to a hard 6,000-char cap, re-bind `SetAside` across rewrites by trimmed text, and **require a `StatementId` on every policy action** so agents cannot evade `SetAside` by omitting IDs.

### 5.3 Neural / Micro-Brane & Hot-Swap Hardening (Slice 7)
- **Carry-preserving live policy hot-swap (`implementations/src/fabric_modules.py:890-904`):** Keep an 8-step `recent_inputs` ring buffer on Surface; on weight swap, replay those 8 inputs from `zero_sd` to re-warm recurrent carry state mid-episode with zero discontinuity spike.
- **Counterfactual OOD abstention + `will_verify` head + detour pruning (`implementations/src/browser_fabric_worker.py:534-565, 951-1125`):** Train fast local policies with an explicit `ABSTAIN` class + `will_verify` BCE confidence head (`tau_act=0.68`, `tau_verify=0.62`), orthogonal-embedding OOD negatives, and detour pruning (strip unverified steps, overwritten edits, and back-and-forth tab switches).
- **3-level Fisher metaplasticity + fp16 parity vectors + `stdout` fd-dup (`fabric_modules.py:812-852`, `glasses_fabric_worker.py:209-243`, `fabric_worker.py:19-23`):** Anchor continuous updates with 3-level Fisher cascade; round-trip weights through fp16 *before* generating 5-step JAX↔Rust golden vectors; isolate JSON-RPC `stdout` via `os.dup(1)` + `os.dup2(2, 1)`.

### 5.4 Companion Adapters, Cogservatory & Distribution (`apps/softmax-mac`, `apps/visualizer`, `ADR-0049`)
- **`desk.swift` macOS adapter tricks (`environments/desktop/helper/desk.swift:93-338`):** `0.3s` `AXUIElement` messaging timeout, `AXSecureTextField` skip, `CGEventSource.counterForEventType` human-takeover detector without keylogging, and `SCContentFilter(desktopIndependentWindow:)` background capture.
- **Chrome MV3 hardening (`extension/loopy_chrome/service_worker.js:31-160`, `content.js:322-346`, `live_chrome_helper.mjs:101-188`):** 15s auto-detaching `chrome.debugger` CDP `isTrusted` clicks, synthetic fallback captures on `chrome-error://`/`chrome://`, 4 Shadow DOM hosts excluded from sensing, React native property-descriptor `value` setter (`environments/web/sdk/loopy.js:145-153`), and headless E2E injecting production `content.js`.
- **Cogservatory causal audit delta & agent onboarding (`benchmark/src/talk.html:195-295`, `extension/loopy_chrome/TEAM_AGENT_SETUP.md`):** Show a before-vs-after causal metric delta (`effect(e)`) under every operator intervention in `apps/visualizer`, and ship a copy-paste `TEAM_AGENT_SETUP.md` prompt for teammates' coding agents.

### 5.5 Empirical Invariants from Loopy's Live Runs (`EVALUATION.md`, `results/`)
- **Strictly type provider/billing/auth outages apart from agent failure (`P-64`, `results/wow/report-continuous-learning.md:132-133`):** Never let HTTP 402/401/5xx trigger Optimizer/Factory stall storms.
- **Runtime owns truncation and never truncates live state (`P-65`, `report-continuous-learning.md:108-113`):** Separate hard budgets for static notes vs live observation frames.
- **Anti-metric-gaming & gate calibration (`EVALUATION.md:33, 67`, `LIMBIC_FEASIBILITY_AUDIT.md:85-109`):** Keep stall/health metrics in hand-written code outside agent write access; calibrate promotion gates via self-comparison (5× likelihood-ratio sequential test); retire tickets only on a later fulfilled run under a newer policy version (`G5`); print `Parts never exercised: N of M` on every eval report.
- **Heuristic vs classifier vs LLM split (`results/decision-models/report.md:5-47`):** Use plain code for loop detection (`going_nowhere`, AUC 0.96, $0) and tiny binary decision models for `action_works` / `stall_matters` (only shipping a model if it beats the plain-code baseline).

---

## 6. Third-Pass Additions (Staleness Guards, Pre-Filter Routing, Policy Rewrite Hygiene, Compaction & Sandbox Isolation)

Recorded from a third-pass mine of `Softmax-Universe/loopy` @ `8f7c047` ([`conversation://8d38afeb-51bb-4a60-ad2b-7f9318cfd86c`](conversation://8d38afeb-51bb-4a60-ad2b-7f9318cfd86c)) across `crates/logos`, `crates/limbic`, `factory/`, `coworlds/`, `environments/{glasses,browser_extension,miniwob}/`, `implementations/src/`, `scripts/`, and `PLAN.md`/`DECISIONS.md`:

### 6.1 Async Staleness, Pre-Filter Routing & Offline Outbox (Slices 1, 2 & 3)
- **Stale-moment drop guard + deadline-checked escalation (`PLAN.md:571-577`, `D145`–`D146`, `environments/glasses/src/offline.rs:211-230`):** Bind every async `llm.complete` / slow-path action to the `moment`/sequence it was requested on + a hard deadline (`25s`, refreshed when awaiting human `Hold`). Drop late/stale replies instead of executing actions the world has moved past.
- **Non-generative `DecisionModel::pick` pre-filter (`crates/logos/src/lib.rs:34-47, 386-415`):** Allow an abstaining fast policy to attach up to 4 candidate `ActionSpec`s; a tiny classifier scores all 4 in one call (stripping `NaN`/out-of-range, `None` never yes) and executes directly if `max >= line` without waking the generative LLM.
- **Non-destructive `ProposeFinish` + first-surprise slow escalation (`environments/browser_extension/src/device.rs:763-800, 1394-1441`):** Clone episode state into `ProposeFinish` without consuming it; if completion-check rejects (`not_fulfilled -> continue`), clear stale answers and force slow-path escalation on the next step so the fast policy cannot loop on `ProposeFinish`.
- **Priority-evicting offline outbox + dual-threshold rollback (`environments/glasses/src/offline.rs:11-25, 175-186`):** When a bounded offline buffer fills, evict stale `Observation`s *before* `EpisodeCheckpoint`s; use a lower surprise threshold when connected (`3`, asking backend) and a higher local auto-rollback threshold when offline (`8`).

### 6.2 Policy Rewrite Hygiene, Scanner Fixes & Compaction (Slices 2, 3, 4 & 5)
- **Full-rewrite policy vs incremental patching (`DECISIONS.md:224`, `D209`) + stale-prose anti-embedding (`factory/wow/SKILL.md:121-122`, `D208`):** Require compiled policies to be regenerated cleanly from statements under a hard size cap (preventing 667 KB / 18-wrapper-layer rot), and reject updates whose `describe()` embeds `>3,000` chars of `>=60`-char verbatim strings from adapter/interface code.
- **Scanner spend-cap zombie guard & threshold-ratchet fix (`PLAN.md:128, 207, 238`):** Skip diagnostic Scanner LLM calls whenever the Factory spend cap is exhausted (avoiding zombie diagnostic loops), and never let Scanner mutate stall thresholds directly (use bounded temporary holdbacks instead).
- **Content-hashed log cursors + pyramidal sleep compaction + head-stride-tail thinning (`implementations/src/sleep.rs:166-350`, `first_sleep.js:52-66`, `serving.rs:385-397`):** Identify logs by hashing their first line so byte-offset cursors survive rotation/renaming; merge oldest adjacent equal-or-smaller stretches when `>80` buckets (logarithmic resolution in bounded memory); thin long step logs by keeping oldest `1/8`, newest `1/2`, and strided middle with skip captions.
- **Confounder exclusion (`unless_changed`) + live 1-in-4 context-withholding A/B test (`implementations/src/statement_checks.rs:68-80`, `PLAN.md:322-332`, `D142`):** Ignore formal-rule trials where unrelated `unless_changed` fields moved in the same window; withhold annotator/memory lines on 25% of eligible live steps under the same policy to measure whether added context actually helps.
- **Unbundled progress counts (`PLAN.md:180-192`, `D132`) + reach-gated attention pull (`crates/limbic/src/lib.rs:117-120, 322-339`):** Never sum distinct progress counters into one scalar (prevents reward hacking); when prioritizing competing background signals, gate `pull = level * reach.max(0.2)` (replayed purely from an append-only log) so unachievable signals never starve useful work.
- **Non-tautological expectation ban (`environments/glasses/src/semantic.rs:336-366`):** Reject monotonic counters (`frame_seq`, `window_seq`, `event_seq`, `clock`, `at_ms`, `tick`) in `ExpectedResult` at admission time.

### 6.3 Adapter Hardening, Sandbox Isolation & Worker Hygiene (`apps/softmax-mac`, `coglets/factory`, `coglet-llm`)
- **Host-private two-tier thermal/battery governor (`environments/glasses/src/invariants.rs:10-46, 151-209`):** Pause background vision peeks at `<25%` battery / moderate thermals, cut on-demand camera at `<15%` / severe thermals, keep audio/control alive down to `>0%`, enforced at sensing, explorer, action masking, and actuator.
- **Browser UX & workflow hashing (`environments/browser_extension/src/invariants.rs:188-204`, `brane_vm.rs:2513-2581, 2878-2936`):** Scrub `chrome://newtab` / `about:blank` to zero-DOM `about:blank` instead of hard-blocking so outbound `OpenUrl`/`SwitchTab` still works; demote AI helper bars (`"help me write"`, `"ask gemini"`) by `-0.65` unless requested; use `skeletonize_for_ngram` + signed FNV-1a word-bigram hashing for zero-dep workflow/cache routing.
- **1ms on-device episodic visual memory + shape-invariant template anchoring (`factory/recipes/pixels/learned.js:1-77`, `factory/wow/SKILL.md:147-232`):** Hash forward view + outcome in a bounded LRU (zero vision model) and anchor UI reads to template-matched elements instead of brittle window percentages.
- **Hardened headless worker wrappers & crash-resilient turn adoption (`factory/agents/claude-code.sh:10-42`, `factory/eve/run.mjs:49-245`, `DECISIONS.md:226` `D211`):** Pass `--strict-mcp-config --setting-sources ""`, enforce cache-aware USD caps (`fresh + 0.1*cacheRead + 1.25*cacheWrite + output`), graceful cancel at `budget - 60s` + detached process-group kill (`process.kill(-pid)`), atomic `mkdir` build locks, `STOP` sentinel + offline `retest --turn N`, and adopt in-flight Factory turns across reconnects.
- **Zero-trust `node:vm` check + strict adapter I/O admission + media-stripped audit logs (`factory/check.mjs:12-107`, `environments/miniwob/src/lib.rs:290-356`, `implementations/src/openrouter.rs:43-88, 230-348`, `scripts/minecraft_subscription.py:25-155`):** Validate candidate JS in `vm.createContext({})` with 2s timeout and bounded action/metadata caps; strip base64 media to byte-length placeholders (`without_pictures()`) in JSONL audit logs; add 10-min circuit breaker on 401/402/403 in provider fallback routers.
- **Spoiler-checked ablation harness + paired shared-episode competition (`scripts/ablation_agent.py:46-65`, `factory/player/WORKSPACE.md:36-85`):** Restore frozen files mechanically after every agent turn during ablations; run candidate and incumbent in paired shared episodes for variance reduction and recycle failed candidates' rollouts as training data.



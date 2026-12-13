---
status: passed
critic_verdict: pass
requires_human_choice: false
subsystems: [rust_runtime, spec_docs]
priority: high
source: eshear/development-of-exceptions (23ef4156)
created: 2026-12-08
routed_at: "2026-12-08T05:55:26+00:00"
---

# Cornet-Fenced Capsule Executor & Versioned Obligations for Coglet's Distributed Runtime

- **Reference implementation:** `eshear/development-of-exceptions` commit `23ef4156` (`users/eshear/semaphore-cornet-runtime/README.md`, `src/capsule_executor.py`, `src/obligations.py`, `src/substrate.py`, `users/eshear/ingest/handoffs/passed/cornet-fenced-capsule-executor.md`)
- **Target crates:** `crates/coglet-runtime`, `crates/coglet-hub` (`kernel.rs`, `work_router.rs`, `gateway_worker.rs`), `crates/coglet-db`

## Problem / Motivation

Coglet's distributed runtime dispatches stateful, multi-step Wasm/host work items across peered hubs, browser providers, inference leases, and external tool workers (`crates/coglet-runtime`, `crates/coglet-hub/src/work_router.rs`, `crates/coglet-hub/src/gateway_worker.rs`). Today, crash recovery and multi-step handoff across host boundaries face four classic distributed-runtime failure modes that flat JSON checkpoints or advisory locks cannot prevent:

1. **Post-dispatch replay and duplicate mutations:** If a worker or host process crashes after dispatching a side-effecting step and restarts from a pre-step checkpoint, re-running the step mutates external/DB state twice (`PostDispatchTokenReplay`).
2. **Stale-version writes:** If context, session state, or a world revision advances while an async tool or remote coglet call is in flight, a late-arriving result can silently commit against stale assumptions.
3. **Exclusive resource double-grants & lease-drop races:** Releasing and reacquiring an exclusive resource (browser tab custody, device/GPU slot, stateful external session) between consecutive host steps $p_i \to p_{i+1}$ lets contenders steal the resource mid-pipeline; conversely, naively freeing a grant after a timeout while the old worker PID is still alive causes physical double-grants.
4. **Premature episode completion & bulk stdout context blowup:** Declaring a coglet turn or workflow complete merely because the local ready queue is empty leaks in-flight obligations, while passing large intermediate tables through inline stdout/JSON re-injects bulk hidden observations into prompt context.

## Reference Architecture (`CornetCapsuleExecutor` + `VersionedObligationRuntime`, `23ef4156`)

The reference runtime in `semaphore-cornet-runtime` solves all four failure modes with `0.0 ± 0.0` safety faults across `540` adversarial multi-process schedules (`os.fork()` crashes, `/bin/sh` workers, concurrent `bump_context_version`, and contended $p_i \to p_{i+1}$ handoffs) and `100 ± 0%` contended step-transfer continuity:

1. **Typed Capability-Matched `(Offer, Waiter)` Semaphores (`src/substrate.py`):**
   - Coordination sites (`site_offers`, `site_waiters`) pair resource offers against waiters using typed capability predicates (e.g., `vram_gb`, `chip`, `scope` — generalized in Coglet to provider capabilities such as `origin`, `profile`, `device_class`, `wasm_feature`, `trust_scope`).
   - Incompatible matches are rejected structurally before any lease is issued, with discrete incidence conservation $B \Delta n + \Delta s = 0$ verified against SQLite pre/post counts.

2. **4-State Exclusive Grant Conservation (`src/obligations.py`):**
   - Every exclusive grant $g$ is partitioned across four mutually exclusive states enforced at every committed SQLite `BEGIN IMMEDIATE` WAL transaction (`_post_tx_check`):
     $$\mathrm{free}(g) + \sum_p \mathrm{held}(p, g) + \mathrm{inflight}(g) + \mathrm{quarantined}(g) = 1$$
     with `site_offers == free` and `pending_obligations ∩ terminal_outcomes == ∅`.
   - `ExternalLeaseAuthority.revoke_and_probe` separates `caller_stopped` from `resource_free`: late stale-version arrivals, mid-step crashes, or externally preempted leases transition $g \to \mathrm{quarantined}$ (retaining a fail-closed sentinel and never re-offering in `site_offers` while externally occupied or while a worker PID remains alive).
   - `transfer_held_grant` atomically re-checks capability predicates and rebinds `(active_holder, active_req_id)` while preserving `(lease_token, lease_epoch)` across consecutive host steps $p_i \to p_{i+1}$ without releasing the grant to pool contenders.

3. **Pre-Dispatch Version-Bound Obligations (`src/obligations.py`):**
   - `issue_obligation` durably persists the named obligation bound to `(frame_id, issue_version, grant_epoch)` in SQLite-WAL *before* external dispatch (`acquire_lease`).
   - Any concurrent `bump_context_version` invalidates the in-flight version; when `receive_result` observes a version or epoch mismatch, it rejects the stale write, rolls back the step savepoint, and routes the grant to `quarantined` until explicit revalidation proves the external side is stopped and clean.
   - Content-addressed pure `!F` `Segment` snapshots strip live authority keys (`held`, `inflight`, `quarantined`, `pid`, `lease_token`, `lease_epoch`); `restore_from_checkpoint` revalidates live leases via `verify_lease` and fails closed into `quarantined` if external authority is unreachable.

4. **SQLite-WAL Fenced Step Leases, Cornet Homing & Handle-Addressed Buffers (`src/capsule_executor.py`):**
   - Multi-step host capsules wrap each deterministic step $p_i$ in an `inflight -> held` WAL obligation paired with a dual SQLite `SAVEPOINT` + workspace/filesystem savepoint so mid-step crashes or nonzero exits roll back cleanly rather than leaking partial mutations.
   - Dijkstra–Scholten pointed-cone `Cornet` completion gating requires `pending_obligations == 0`, zero owned `inflight`/`held`/`quarantined` grants, and zero `local_busy + deficit` across the engagement tree before emitting `complete`.
   - `SegmentSliceHandle` (`sqlite` `< 8 KB`, `mmap` `>= 8 KB`, `<= 512 B` inline stdout fence) passes compact `O(1)` descriptors (`handle_id`, `uri`, `sha256`, `byte_size`, `row_count`, `schema`) across capsule step yields instead of raw bulk stdout.

## Proposed Coglet Design

### 1. Typed Capability Semaphore Table in `coglet-db` / `coglet-hub`

Introduce a persistent SQLite-WAL coordination schema in `crates/coglet-db` (exposed via `crates/coglet-hub/src/work_router.rs` and `crates/coglet-runtime/src/admission.rs`):

- `coord_grants(grant_id, capability_json, state, holder_id, req_id, lease_token, lease_epoch, issue_version, owner_pid, owner_pid_starttime, quarantine_reason)` with `CHECK (state IN ('free', 'inflight', 'held', 'quarantined'))`.
- `coord_obligations(req_id, frame_id, grant_id, issue_version, grant_epoch, status, savepoint_digest, created_at, settled_at)` with `status IN ('pending', 'accepted', 'rejected_stale', 'cancelled', 'failed')`.
- `coord_waiters(waiter_id, frame_id, predicate_json, enqueued_at)` matched strictly against `state = 'free'` grants whose capabilities satisfy `predicate_json` (e.g., browser provider origin/profile, inference quota class, local device lock).

Run a transactional post-check invariant verifier in debug/test builds (and as a lightweight SQL trigger or `BEGIN IMMEDIATE` assertion in production) guaranteeing `free + held + inflight + quarantined == 1` per `grant_id` and `pending ∩ terminal == ∅` per `req_id`.

### 2. Pre-Dispatch Version-Bound Obligation Gate in `coglet-runtime`

Wrap external host-call dispatch (Wasm host imports, browser provider actions in `crates/coglet-runtime/src/execution/browser_runtime.rs`, peered RPCs in `crates/coglet-hub/src/peering_service.rs`) with a two-phase fenced flow:

1. **Pre-dispatch WAL commit:** Atomically allocate `(req_id, issue_version, grant_epoch)` in `coord_obligations`, transition the matched grant `free -> inflight`, and record the pre-step DB/workspace savepoint digest *before* invoking the external provider or subprocess.
2. **Result fence (`receive_result`):** On return, verify `current_context_version == issue_version` and `active_lease_epoch == grant_epoch` inside `BEGIN IMMEDIATE`.
   - **Match + success:** Commit state delta, mark obligation `accepted`, and either transition `inflight -> held` (if more steps in the same capsule own the grant) or release to `free` after confirming caller stop.
   - **Mismatch / crash / nonzero exit:** Roll back the step savepoint, mark obligation `rejected_stale` or `failed`, and transition the grant to `quarantined` until a dedicated `revalidate_quarantined_grant` probe confirms external custody is released.

### 3. Atomic Step-to-Step Handoff & Cornet Completion Gating

- For multi-step host pipelines (e.g., browser navigation -> DOM extraction -> artifact write, or multi-stage Wasm transform chains), implement `transfer_held_grant(grant_id, from_step, to_step)` so linear custody transfers across `p_i -> p_{i+1}` without ever dropping the grant back into `free`.
- Replace ready-queue-empty turn/episode completion checks in `crates/coglet-hub/src/kernel.rs` with Cornet deficit-zero gating: a frame/episode may transition to `complete` only when `pending_obligations == 0`, `owned_grants(inflight | held | quarantined) == 0`, and child-frame deficit is `0`.
- Strip all live custody fields (`lease_token`, `lease_epoch`, `owner_pid`, `held`/`inflight`/`quarantined` handles) when serializing pure coglet checkpoints; on restore, fail closed into `quarantined` for any lease that cannot be re-verified against its external authority.

### 4. `SegmentSliceHandle` for Bulk Host-Step Payloads

Enforce a `512 B` inline stdout/payload budget for multi-step host capsule yields in `coglet-runtime`, storing larger intermediate tables/blobs in `coglet-db` (SQLite BLOB `< 8 KB`) or content-addressed `mmap` files (`>= 8 KB`) and returning only `{ handle_id, uri, sha256_16, byte_size, row_count, schema, storage }` to the Wasm guest or LLM turn context.

## Acceptance Criteria

- [ ] SQLite-WAL `coord_grants` and `coord_obligations` schema lands in `crates/coglet-db` with `BEGIN IMMEDIATE` enforcement of `free + held + inflight + quarantined == 1` and `pending ∩ terminal == ∅`.
- [ ] Capability-matched `(Offer, Waiter)` matching rejects mismatched resource offers structurally (tested across browser provider custody and exclusive worker grants).
- [ ] Fault-matrix test suite (post-dispatch crash + resume, concurrent `bump_context_version`, mid-step nonzero exit, contended $p_i \to p_{i+1}$ transfer) achieves `0` duplicate mutations, `0` stale accepts, `0` leaked obligations, and `100%` contended step-handoff continuity.
- [ ] Checkpoint serialize/restore tests verify live lease fields are stripped on serialize and unverified leases fail closed into `quarantined` on restore.
- [ ] Episode completion tests verify a frame cannot complete while any obligation is `pending` or any owned grant is `inflight`, `held`, or `quarantined`.
- [ ] `SegmentSliceHandle` enforces `<= 512 B` inline step yields and keeps prompt descriptor size `O(1)` across `1 KB` to `256 KB` intermediate payloads.

## Decision & Outcome

Cold Critic at Coglet `227167e86fd3d4ab6f85b05d766aa36d6ac81693`: **pass for now**, not a refutation of versioned obligations or evidence that all failure modes are solved. Do not dispatch the proposed cross-runtime rewrite.

- The premise that Coglet has only flat checkpoints/advisory locks is incomplete. `crates/coglet-hub/src/work_router.rs` (`Store::work_router_poll_dispatch`) already couples the current authority check and one transport poll to the Store writer transaction. Its assignment path explicitly treats assignment as possibly entered and does not reassign it. `crates/coglet-proto/src/peering.rs` (`PeeringSession::route_fenced`) requires an unknown remote effect after a permitted poll to remain unknown. `crates/coglet-hub/tests/work_router_live.rs::live_authority_revoked_while_reply_blocked_resets_stream_unknown_and_never_resends` specifies no resend after revocation. These are existing boundaries to investigate and extend, not proof of universal exactly-once execution.
- A SQLite/filesystem savepoint cannot undo an external browser click, remote provider request or subprocess effect that already escaped. Rejecting a stale result must not relabel that effect as unexecuted or authorize replay. The reference's reported 540 schedules are source claims, not independently reproduced Coglet evidence, and do not establish external-effect rollback.
- The proposal combines a persistent coordination schema, runtime dispatch changes, provider custody, distributed completion and payload storage without a narrow failing Coglet fixture or a migration from existing request IDs/authority/WorkRouter states. Broad hooks into the current browser and Work custody work add collision and qualification cost before a demonstrated benefit.

Required invariant: preserve original request identity, effect uncertainty and existing authority/grant checks across restart; never infer external resource release or undo from a local rollback. No production process exclusion, drain or new fence is requested by this decision.

Suggested mechanism for reconsideration: first supply one bounded, offline, failing black-box case against the existing WorkRouter or provider path, identify its exact writer/effect boundary and the existing guard that cannot enforce the invariant, then propose one compatible patch with positive and stale/crash/refusal fixtures. Preserve unknown/nonretryable outcomes unless an external authority proves a safe transition. A new coordination substrate is only one possible mechanism, not a prerequisite.

Calibration: `repopt base-rates --subsystems rust_runtime --slices 1` observed 35 repo samples, zero subsystem-matched samples, p50 18.3m and p90 795.9m. All recorded dollar values were zero; cost is unknown, not free. These are one-slice fallback observations, not an estimate of this multi-component rewrite and not grounds to fit it under the 90m auto-approval cap.

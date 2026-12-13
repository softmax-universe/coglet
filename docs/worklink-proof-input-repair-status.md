# Isolated WorkLink proof input repair status

## Required invariant

Preserve every original attempted fixture and WAL. A new attempt must use its own identities, target, clock endpoint and pristine Face runtime. No WAL clearing, grant widening or replay is an acceptable repair.

## Landed repair

PR #707, head `27b8c48d665853892f50e74c3f73b8b31a11dfdc`, merged as `59ebfda4096b4918798ee989a2552fb337091a2a`. All exact-head checks were SUCCESS or SKIPPED when merged. It removes the unrelated required LLM capability only for authenticated remember/recall Work; it does not grant memory Work LLM access.

## Verified local input repair

The retained r3 operator bound its current executor's readiness endpoint under the r2 socket path while the proof queried r3. Corrected the isolated operator's one socket literal, rebuilt it successfully, and replaced only the isolated operator executable. The live clock query then returned version 2, `ok: true`, with the exact r3 runtime ID. Native preflight passed. Existing fixture histories were preserved.

The r4 preparation script was corrected before installation to use its own socket path as well. Its setup and install/start/status checks passed at step zero; pristine transfer was verified. Its live clock query also returned version 2 and `ok: true` for the exact r4 runtime ID.

## Retained failed attempts

On the designated mini, both evidence files remain under:

- `/Users/daveey/Library/Caches/hermes-coglet-fixtures/worklink-proof-1d851-r3-proof.json`
- `/Users/daveey/Library/Caches/hermes-coglet-fixtures/worklink-proof-1d851-r4-proof.json`

Both report `failed_or_unknown`, start passed, remember failed, native silent loop false. Fixture directories retain runtime WALs, attempt markers and logs. Do not rerun them as fresh attempts.

The hosted r3 attempt reached `installed_work.rs` native dispatch and logged `installed Work native dispatch refused: other` at 2026-12-13 11:24:14 UTC. That temporary diagnostic classified errors rather than retaining their complete text, so the underlying error is not established.

The fresh r4 attempt failed earlier: `installed Work calibration refused: peer_observation` at 2026-12-13 11:28:49 UTC. The native helper's retained log subsequently ended with `surface connection: Invalid argument (os error 22)` during teardown; that later error is not established as the calibration cause.

Both hosted services were active after these observations.

## Targeted control

A temporary test modification attached the actual runtime to the existing native memory test session and called the public `pump_dispatch` instead of private `run_native`. The compiled Work Wasm control passed for remember and recall: one test passed, zero failed. No pending LLM request was produced. This modification was exploratory and has been reverted, not proposed as product code.

Command used on the retained hosted source copy:

    COGLET_WORK_JOIN_WASM=<r4>/guest-target/wasm32-wasip1/release/coglet_fast_loop_work.wasm cargo test --offline -p coglet-runtime --features native-engine,device calibrated_native_memory_needs_no_llm_lease -- --ignored --nocapture

## Internal handoff

No full silent-loop or installed-app acceptance is claimed. The remaining issue needs bounded original-clock/native-dispatch integration diagnosis, not more fresh fixtures. Relevant writer/authority boundaries:

- `crates/coglet-hub/src/installed_work.rs:300`: authenticated original request clock calibration.
- `crates/coglet-hub/src/installed_work.rs:363`: native dispatch after successful calibrated admission.
- `crates/coglet-hub/src/work_router/work_admission.rs:187`: exact retained assignment execution window.
- `crates/coglet-hub/src/peering_service/work_clock.rs:76`: original runtime clock socket relay.

Suggested mechanism: inspect the retained r4 origin's authenticated original clock relay and the r3 exact native dispatch error path using a bounded local integration control. Do not manufacture successful receipts, reset attempted state, weaken authorization or create a new security subsystem.

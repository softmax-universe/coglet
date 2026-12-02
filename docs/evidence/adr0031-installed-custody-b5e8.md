# ADR0031 installed custody qualification at b5e8eca

Source `b5e8eca49f15ec4e75355838437169e5c90cd998`, parent
`c64eadb46bf927cb3ada303e4f3cd25bb3fed282`, PR235 DRAFT.
This is an observed-result transcription, not a fabricated raw log or whole-card approval.
Commands ran in the task's original repo clone on the Linux worker.

## Named migration

All three original test names remain:
- `installed_push_cases::installed_push_stale_authority_fails_closed`
- `installed_push_original_id_queued_then_applied`
- `start_and_restart_revalidate_installed_artifact_not_newer_staged_ref`

The first two send real signed patches over encrypted iroh. A TEST-LOCAL clock
callback opens a separate read-only WAL-mode SQL connection and panics only
when it observes that exact original ID COMMITTED queued. An explicit counter
proves this intended seam executed. Tokio reports stream reset; old Authority
and service mutexes are intentionally poisoned. Retire waits for actual original
coordinator retirement/flock release. The original WAL has no terminal receipt
or code cut and retains initial live tree. Queued successor retains code_pending.
Fresh Authority/handler autonomously recovers SAME original; expire/revoke/replace
before recovery yields OWN failed/permission_denied receipt, not application.
Signed bytes/request/digest/peer/actor/ticket/pins/device and terminal audit are
compared across reopens. Applied recovery creates exactly one signed cut; refused
recovery creates none. Both paths clear code_pending. An identical original
install retry returns its historical receipt without rewinding current code.

The artifact test records OWN failed/invalid_argument receipt for a genuinely
invalid Wasm replacement; original signed root remains live/startable and native
recover_running works. Failed delta is not applied root staging, so its install
selector is permission_denied, not the retired accepted-ref conflict. Stop and
reopen preserve original artifact, zero cuts and immutable failed audit.

Limits: callback panic/handler reopen is NOT actual cogletd SIGKILL, NOT a
wire-observed QUEUED receipt, NOT concurrent verifier revocation or changed-Wasm
execution. Persisted code_pending is not a running-step blocking experiment.
Existing installed_push_applies_at_step_boundary separately exercises actual
Engine execution/mutex ordering. Original daemon proof remains failing/open.

## Actual commands/results

Common focused arguments after the single `--`:

```
installed_push_cases::installed_push_stale_authority_fails_closed installed_push_original_id_queued_then_applied start_and_restart_revalidate_installed_artifact_not_newer_staged_ref
```

These are three OR name filters, NOT repeated `--exact` flags. An initial repeated
`--exact` invocation was rejected by libtest before any tests; no test result
was inferred from that refusal.

1. Baseline c64: `env RUST_TEST_THREADS=1 cargo test --locked -j2 -p coglet-runtime --test device_lifecycle -- <three filters>`: 0PASS/3FAIL/0ignored/42filtered,34.49s,exit101. Two removed-validator waits; old install expectation conflict vs actual permission_denied.
2. Final source b5e8: same command: 3PASS/0FAIL/0ignored/42filtered,6.95s,exit0.
3. Final source b5e8: same with `--features native-engine` before `--test`: 3PASS/0FAIL/0ignored/73filtered,7.40s,exit0.
4. `cargo clippy --locked -j2 -p coglet-runtime --all-targets -- -D warnings`:PASS exit0.
5. Same Clippy with `--features native-engine`:PASS exit0.
6. `cargo fmt --all --check` and `git diff --check`:PASS exit0.
7. FULL target `timeout 600s env RUST_TEST_THREADS=1 cargo test --locked -j2 -p coglet-runtime --test device_lifecycle`:45tests,42PASS/3FAIL/0ignored/0filtered,167.59s,exit101. Owned process proc_08ea3300cea6/PID3377473 exited; entire79-line output read back. NOT full package/native/CI green.

Full-target remaining failures:
- `installed_push_crash_reconciles_exactly_once`: old validator marker removal ENOENT at device_lifecycle.rs:2478, before queued admission proof.
- `receiver_tests::fetch_tests::receiver_fetch_rechecks_revocation_after_metadata_before_data`: old transfer observer authorized0 vs1.
- `receiver_tests::fetch_tests::receiver_fetch_serves_only_explicit_signed_snapshot_under_exact_scope`: Session rejects removed Git request against current schema.

All 42 other default target names passed, including root queued daemon death,
installed step boundary, >128 recovery pagination, current controls/receipts and
all three migrated names. Full target is still RED, not an acceptance exception.

## Failed development attempts retained

Returning None from a trusted clock AFTER queued admission is not a pre-effect
pending barrier: production can durably fail permission_denied in WAL while SQL
remains queued. Both intended no-WAL-receipt assertions caught this, so final
source uses bounded explicit panic at that exact pre-effect callback instead.
Its RPC ends in TransportError/stream reset, not a typed unavailable reply.
First Clippy flagged needless & on an existing borrowed ID; corrected.
After genuine queued recovery, original install retry returned applied original
receipt; original conflict/denial assumption was corrected under idempotency,
and no-rewind/WAL-cut controls retained. No production semantics/timeouts changed.

## Independent scoped review

- sa-0-8681f8e7: exact2ec3b07828ed3b80fc12fe3f27ae036c445a3712, static APPROVE four-file delta. Nonblocking missing fence-clear oracle fixed in b5e8.
- sa-0-a95b522a: exactb5e8eca49f15ec4e75355838437169e5c90cd998 vs c64, separate execution, static APPROVE four-file migration; no Cargo (parent owned full target). Re-read actual receiver/store/retirement/permission mapping. NOT whole-card review.

Branch remote read back exactb5e8; PR235 OPEN+DRAFT. ADR247 exactb1cfc33
required rollup successful, independently reviewed; already queue position1,
AWAITING_CHECKS. Queue admission is NOT merge or dependent attach clearance.
Sweep eb0e28 exactc64 red CI retained. No new cards/worktrees/live subprocesses,
no merge/deploy, no full-package/exact-final-head CI clearance.

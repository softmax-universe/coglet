# ADR-0031 queued-recovery execution evidence

Observed 2026-11-29 UTC by the admitted worker for `t_01a2104f04bd501f`.
This is a transcription of actual tool results, not a raw test log or full-card qualification.
Source: `396cf41` plus review fixes `d900312` and `1d46e1b8cb0dd19a199a62378620a2370638f945`; base `d78f9ef`.
PR235 remains DRAFT / DO NOT MERGE OR DEPLOY.

## Focused regression

Run once in each profile, with `RUST_TEST_THREADS=1`:

```
cargo test --locked -j2 -p coglet-runtime [--features native-engine] --test device_lifecycle -- --exact \
  hub_receipt_preinstall_original_push_completes_before_install \
  hub_receipt_preinstall_rechecks_authority_after_queued_admission \
  hub_receipt_preinstall_superseded_original_never_borrows_new_boundary \
  installed_push_cases::installed_push_drains_more_than_one_recovery_batch \
  hub_receipt_cogletd_sigkill_recovers_original_scope_and_no_duplicate_install \
  hub_receipt_original_push_retry_retains_single_boundary \
  hub_receipt_pending_recovery_selects_current_original_intent \
  hub_receipt_queued_never_applied_without_boundary \
  hub_receipt_survives_restart
```

At d900312, default: 9 passed / 0 failed / 0 ignored / 36 filtered, 74.84s, exit0.
Native-engine: 9 passed / 0 failed / 0 ignored / 67 filtered, 72.77s, exit0.
After the 1d46e1b authority-release ordering fix, the affected exact authority test passed again in default (7.07s) and native-engine (5.11s), 1 passed each / 0 ignored, exit0.

Strict `cargo clippy --locked -j2 -p coglet-runtime --all-targets -- -D warnings` and the same command with `--features native-engine` passed at d900312; native Clippy passed again at 1d46e1b. `cargo fmt --all -- --check` and `git diff --check` passed.

Native-engine here identifies a feature profile. The preinstall recovery test proves actual daemon SIGKILL/reconnect/original queued custody and install, not guest execution or changed-Wasm activation. Pagination has a genuine installed wire/WAL winner plus 130 explicitly test-local persisted rows, not 130 wire admissions.

## Complete default lifecycle target, still RED

At d900312:

```
timeout 600s env RUST_TEST_THREADS=1 cargo test --locked -j2 -p coglet-runtime --test device_lifecycle
```

Owned process `proc_7cd287392739`, PID2814257, was awaited to natural exit101.
Actual summary: 45 tests; 39 passed / 6 failed / 0 ignored / 0 filtered; 191.08s.
This is the entire default target, NOT the full runtime package or native target.

Remaining failures:

- `installed_push_cases::installed_push_stale_authority_fails_closed`: removed validator second-pass marker timeout, device_lifecycle.rs:2796 on that source.
- `installed_push_crash_reconciles_exactly_once`: retired validator marker-file removal ENOENT, device_lifecycle.rs:2441.
- `installed_push_original_id_queued_then_applied`: removed validator second-pass marker timeout, device_lifecycle.rs:2796.
- `receiver_tests::fetch_tests::receiver_fetch_rechecks_revocation_after_metadata_before_data`: expected retired fetch callback count1, observed0, receiver_fetch_tests.rs:192.
- `receiver_tests::fetch_tests::receiver_fetch_serves_only_explicit_signed_snapshot_under_exact_scope`: obsolete fetch request rejected by current method schema, receiver_fetch_tests.rs:135.
- `start_and_restart_revalidate_installed_artifact_not_newer_staged_ref`: actual permission_denied vs obsolete expected conflict at device_lifecycle.rs:1263; remaining setup/recovery semantics require conversion, not merely error relabeling.

No background process remains from this target.

## Independent scoped review

- sa-0-0e2da575 at 8d08d62 requested exact daemon installed tree/generation and ordered renewed-pin recovery observation; fixed by d900312 and both independently validated by the next reviewer.
- sa-0-9295932d at d900312 found completion fault released before invalidation while an old recovery owner could still apply. Fixed by holding the SQL fault until authority invalidation in 1d46e1b.
- sa-0-00e75b56 independently APPROVED exact 1d46e1b full five-file scoped delta from d78f9ef, source-only. Not whole-card approval or independent test execution.

Original full conformance, native package, Git deletion, final CI, whole-card independent review and merge queue gates remain open. ADR247 was read back OPEN/unmerged at 04:13:26Z; dependent attach implementation remains gated.

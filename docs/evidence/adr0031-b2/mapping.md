# ADR-0031 B2 — obsolete Git-consumer test disposition

Base `d10a7619`. Classes: (a) retained historical custody, (b) current patch/install
negative, (c) removed Git-export behaviour archived under ADR-0031 (archive is NOT a PASS).
Replacement run: `replacement-negatives.log` (lib `patches_tests` 12 PASS; `manage_patch` 6 PASS;
`manage_store_recovery` 5 PASS + 1 ignored child helper, exit 0).

## proto `tests/accepted_refs.rs` (19 failing + 2 ignored, removed)

| Removed test | Class | Current coverage |
|---|---|---|
| precredit_checks_current_authority_and_latest_watermark_without_mutation | b | manage_store_recovery::precredit_and_original_retry_recheck_authority_without_storage_mutation |
| store_rejects_metadata_outside_trusted_routing_pins | b | manage_patch::signature_pins_router_target_and_every_patch_field |
| store_atomicity_rolls_back_audit_and_ref_on_write_failure | b | patches_tests::admission_commit_gate_rolls_back_both_before_and_after_insert |
| store_cas_refuses_wrong_old_tip_and_authoritative_replay | b | manage_patch::frozen_patch_conflict_replay_paths_and_executable_gate |
| store_restart_preserves_watermark_statement_tip_and_retained_bundle | b | manage_store_recovery::patch_process_death_retains_exact_original_custody |
| store_replay_is_identical_only_and_never_rewinds | b | manage_store_recovery::independent_patch_writers_never_rewind_a_newer_generation |
| store_concurrent_authoritative_writers_have_one_cas_winner | b | manage_store_recovery::independent_patch_writers_have_one_cas_winner_and_retained_loser |
| store_concurrent_observers_cannot_overwrite_newer_completion | c | observer (fetch) role removed; no tail equivalent invented |
| store_rechecks_revocation_after_validation_even_for_identical_retry | b | patches_tests::patch_scope_revocation_and_boundary_policy_do_not_advance_watermark; installed_patch_sql_mirror_recovers_original_wal_after_revocation |
| store_rechecks_generation_pins_and_exact_scope | b | manage_patch::installed_base_and_watermark_are_independent_from_candidate_generation + signature_pins test |
| store_expiry_at_final_check_rolls_back_every_write | b | manage_store_recovery::expiry_after_synthetic_verification_leaves_original_queue_and_no_effect; patches_tests::patch_admission_rolls_back_on_runtime_id_collision_and_rechecks_time |
| store_process_restart_recovers_before_and_after_commit | b | manage_store_recovery::patch_process_death_retains_exact_original_custody (child helper) |
| git_operation_store::installed_receipt_pressure_terminalizes_original_sql_id_after_failed_commit | b/a | hub_receipt_* (MANAGE_MIGRATION.md) and B1 daemon tests (mapping by name; pressure-specific case not independently re-proved, B4 to confirm) |
| git_acceptance_session::real_iroh_validated_git_fetch_* , published_code_fetch_* | c | removed hub.git.fetch export |
| git_push_acceptance::real_iroh_code_push_process_restart_replays_original_receipt | b | B1 `installed_push_crash_reconciles_exactly_once` + root `hub_receipt_cogletd_sigkill_*` |
| git_push_acceptance::real_iroh_validated_code_push_provenance_replay_and_post_fin_slots | b/c | patch replay/CAS above; Git bundle/Wasm provenance validation is removed behaviour (source_tree/admission tests cover trusted FS) |
| git_push_acceptance::real_iroh_post_fin_deadline_panic_and_serve_abort_release_custody | b | transport/quarantine suites (post-FIN caller slots) retained; mapping by name, B4 full proto run confirms |

## proto `tests/git_session_iroh.rs` (2, removed)
Streaming `hub.git.*` Session dispatch; method removed. Class c. Streaming ordering/FIN is
covered by `manage_stream_iroh`, `stream_credit_iroh`.

## runtime `receiver_fetch_tests` (2 failing, removed)
`receiver_fetch_serves_only_explicit_signed_snapshot_under_exact_scope`,
`receiver_fetch_rechecks_revocation_after_metadata_before_data`: class c (removed Git export;
no invented tail equivalent). Disclosure revocation for streams: guarded_transfer revocation tests.
Same-file `receiver_action_expired_is_retained_without_dispatch_or_outcome` retained (module
renamed `action_tests`). Dead `git()` subprocess helper in device_lifecycle.rs removed.

## Not done here (D)
Production `receiver_fetch.rs`/`fetch_snapshots`, `accepted_refs` module (still used by
runtime device.rs and runtime_boundary) remain until D replacement of historical custody.

# Exact original camera return: requirement-to-test map

This is an opt-in Rust embedding seam, not a camera provider, product wrapper,
C ABI, physical-device or native-Mini qualification. Synthetic replies only.
All camera tests live in `execution::guest_read_tests::camera_return` and execute
real WAMR guest reads through SurfaceSession with a pinned test-only extension
catalog. The fixture schema is deliberately permissive about text sizes so the
registration byte-bound checks can be tested independently.

| Required invariant | Named test (`guest_camera_return_` prefix) |
| --- | --- |
| Same exact original successful payload; one observation; double release one-shot; no history registration | `exact_original_once_no_second_observation_or_export` |
| Every caller association field including exact camera and question | `forged_origin_and_duplicate_registration_refused` |
| Closed four args, missing/type/capability refusal (registration seam with deliberately corrupted retained bytes) | `closed_original_args_registration_guard` |
| UTF-8 byte maxima, empty/over bounds, lowercase hexadecimal epoch | `utf8_bounds_match_original_pending_args` |
| No opt-in, no native disclosure | `unregistered_reveals_nothing` |
| Product denial and source-incarnation ABA | `product_fresh_denial_and_owner_aba` |
| Cancel/drop irrevocable | `cancel_and_drop_are_irreversible` |
| Negative, malformed, mismatched owner/epoch | `mismatched_response_owner_epoch_and_adapter_error_have_no_value` |
| Original grant/source epoch revoked or replaced | `runtime_revoke_and_epoch_aba`, `successor_session_cannot_inherit_original` |
| Late and foreign correlation | `expired_original_is_sanitized_not_resampled`, `foreign_reply_correlation_cannot_consume_original` |
| Durable terminal exists before boundary entry; final gate/expiry/cancel under product fence | `final_fence_after_guest_durability_and_inside_product_boundary` |
| Terminal persistence crosses original deadline; durable guest success but no native value | `expiry_during_terminal_commit_suppresses_native_only` |
| Reopen discards return registration, no history recovery or resample | `restart_discards_registration_and_never_replays_or_resamples` |
| No new durable state/files/logs/events/archive authority | `adds_no_durable_state_files_logs_events_or_history` |

The pre-existing `originating_return::guest_read_return_*` suite remains intact
and exercises the unchanged selected-query/FindMy-shaped API, including prepared
release subprocess death. The broader `guest_read_tests` suite retains private
archive/default-denial, resource, source-pin, authority, deadline and replay
coverage. Source-pin predicate tests and registration-seam malformed-byte tests
are not installed product or actual provider mutation qualification.

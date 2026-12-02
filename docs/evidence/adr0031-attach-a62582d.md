# ADR-0031 B3 service repair evidence — a62582d

Task t_01a2104f04bd501f; PR235 remains DRAFT / DO NOT MERGE OR DEPLOY.
Source: `a62582da71be05f03932f23e965e497fa5549207` (repair commits
057a3ace96b95525a6391ef1bad16b5a225250d2 + a62582d, on 40653b2f).
Original acceptance is unchanged. This closes scoped service-review findings,
not B3's actual CLI/runtime qualification or the whole card.

## Changes and proof boundaries

- Lazy authority-loss purge affects only the original ID, not newer observations
  at the same device/target. Actual peer revoke and grant generation/revoke cuts
  purge affected private rows in the SAME SQL transaction as authority changes.
  A method cut does not purge the independent observation method.
- Persist exact active UID/device/target mapping digests. Trusted mapping
  replacement/retirement and private purge share one commit. Old Service objects
  cannot authorize a retired mapping; unrelated policy limits/mappings do not
  change a mapping's digest. Original receipts/IDs remain permanent.
- Missing trusted time/storage uncertainty denies without deleting committed
  private bytes. Definitely lost authority purges; current registration,
  enrollment, exact actor/non-ticket scope, grants/delegation and expiry are
  still independently intersected, including a fresh post-verification sample.
- Add a real Session credit callback immediately before the sole bounded 65536
  credit frame. Denial drops StreamGuard and releases the scheduler permit.
  Runtime historical-path authorization is NOT qualified by the fixture peer.
- Serialize admission/live-worker publication, preauthorize before capacity
  disclosure, clean observer entries on worker unwind, and terminalize same-epoch
  orphan retries unavailable without dispatch. Permanent purged tombstones deny
  retrieval regardless of original receipt state, including queued originals.

## Executed results

`cargo build --locked -j2 -p coglet-transform --bins`: exit0, BOTH binaries rebuilt
before hub qualification (not merely clippy/check).

Exact-source full package command, host, start/end and terminal exit are retained
in [raw log](adr0031-attach-a62582d.log):

`cargo test --locked -j2 -p coglet-hub --no-fail-fast`

**161 PASS / 0 FAIL / 3 ignored / 0 filtered**, 37 target summaries, exit0.
Counts aggregated from every `test result:` summary with jq, not inferred from
library tests. Existing helper ignores remain explicit; this is not B4's runtime
or proto package inventory and does not claim all ignored helper invocation.

Focused `--test operator_attach_service --test operator_attach_private`:
**18 + 6 PASS**, zero failures/ignores, exit0. New named cases include:

- operator_attach_clock_uncertainty_preserves_original_private_bytes
- operator_attach_stale_original_purge_does_not_strand_new_basis
- operator_attach_unrelated_policy_limits_do_not_retire_original
- operator_attach_peer_revoke_private_purge_is_atomic_before_any_retry
- operator_attach_postread_store_failure_same_epoch_never_resamples
- operator_attach_concurrent_exact_retry_and_capacity_nondisclosure
- operator_attach_credit_denial_cancels_stream_and_releases_transfer_slot
- operator_attach_grant_revoke_purges_only_affected_method_in_transaction
- operator_attach_mapping_retirement_purge_rollback_and_old_service_fence
- operator_attach_mapping_digest_is_exact_and_unrelated_mapping_independent
- operator_attach_purged_queued_original_stays_denied_after_reprovision

`cargo clippy --locked -j2 -p coglet-hub -p coglet-proto --all-targets -- -D warnings`,
`cargo fmt --all -- --check`, `git diff --check`: exit0.

## Independent scoped review / retained failures

Separate session sa-0-217b4338 reviewed40653b2f: CHANGES, findings repaired.
Separate session sa-0-eac0a8a3 reviewed057a3ac: CHANGES; independently reproduced
purged queued ID + identical reprovision returning unavailable instead of sticky
pre-disclosure denial. Fixed in a62582d; added exact regression, no waiver.
Separate session sa-0-50f548b0 reviewed exacta62582d: **APPROVE scoped repairs**,
independently executed exact tombstone regression1, full attach18, private race2;
no source edits. This is not final whole-card review.

Retain earlier test failure: original restart test used a100ms socket wait then
opened a second Kernel while the original worker could already expire. It
observed deadline_exceeded rather than unavailable. Replaced that racy entry with
immediate actual queued-admission readback before second-epoch recovery; separate
300ms deadline negative remains. This is handler-epoch recovery, NOT daemon death
or stability proof. Test compilation initially used unsupported rusqlite u64
FromSql; corrected assertion types to i64. No production deadline was raised.

## Retained exact40653b2f hosted failures

Fresh GitHub run headSha readback confirmed40653b2f for runs46232531430,
46232531444 and46232531426. Downloaded completed job logs directly (whole Rust run
was still in_progress, so gh run --log-failed could not retrieve them).
Raw logs: [directory](adr0031-ci-40653/).

- Python job141251304415/run46232531444: visualizer tests still expect
  runtime.debug_step while actual cogletd emits runtime.manage_step; three named
  failures in test_browser/test_observer. Consumer migration, not attach proof.
- Apple runtime job141251304240/run46232531426: manage_control tests unwrap a
  timed-out transport request (including installed patch and alias cases).
  Logs retained; timing/root cause remains unresolved, not labelled flaky.
- iOS job141251304439/run46232531426: actual ENOSPC writing coglet-fs/bytes/regex
  artifacts under actions-runner-coglet-a. Swift job141251304168/run46232531413:
  libtool write64 errno28. Host pressure evidence, not source correctness proof.
- Transform-publication job141251382127/run46232531430: cargo test hub feature
  r3-qualification/test build --no-run --message-format=json exits101 with seven
  compiler errors; raw log omits decoded compiler-message stdout. Must reproduce
  that exact feature command/read its machine output; do NOT assume historical
  duplicate-sha2 diagnosis from download lines.
- Rust-core job141251891585: prerequisite gate observes skipped!=success after
  publication failure; missing proof artifacts are consequences, not clearance.

No hosted failure is repaired or waived by this service-only evidence.

## Single next gate

B3 actual CLI local socket -> router Service -> unmodified DeviceHandler/cogletd
read/tail qualification: historical log-path rule, finite cancellation/credit,
restart cursor continuity and no implicit pause/start/write/event/guest step.
Also wire protected ObservationPolicy loading + provision/retire in router binary
startup, which is STILL UNWIRED in main.rs. Keep current persistent policy/store
setup and the161PASS evidence; do not redo admission primitives.
Then B4 complete proto/runtime default/native PACKAGE inventories, C durable/native
gaps, D Git deletion/locks and E final exact-head whole-card CI/review/merge queue.

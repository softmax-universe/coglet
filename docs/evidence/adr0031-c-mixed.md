# ADR-0031 C: authenticated mixed historical/current recovery

Source: `f60c94635ea61d2ea6b4fa23203b516b1accce29`, repaired tests at
`3f38f10e38c946715036b7fac527a5f96d59beb5`. Sole integration owner, PR235
DRAFT / DO NOT MERGE OR DEPLOY. This is a scoped C increment, not whole-card
approval, final inventory or required-CI clearance.

## Implementation

`recover_setup` no longer treats an active filesystem Patch as a VerifiedRef
merely because installation used a historical signed root. It captures the
immutable identity, original setup and ordered revisions under coordinator
custody; releases it for artifact work; then compares the exact history and
actual live code under custody before returning verified setup.

Every historical root/intermediate successor is separately signature-verified
against configured router/target, retrieved by its exact signed audit identity,
and processed by the existing real isolated bounded validator. Its authenticated
manifest and code projection must equal the retained node, including paths later
overwritten. Historical predecessor links and increasing generations are checked.
An installed selected root may legitimately have non-null `old` and generation5.
Each current patch is independently prepared against the authenticated predecessor
filesystem tree/generation (not its Git OID), with original router/target and no
mixed-format payload. Current executable policy and live manifest/files are
rechecked. No retired wire or new execution authority is introduced.

## Named evidence

Raw logs/status JSON are in `adr0031-c-mixed/`; `manifest.json` independently
counts result summaries and SHA256 hashes the retained bytes.

- Full default runtime LIBRARY: **165 PASS, 0 FAIL/ignored/filtered**, exit0.
- Full native-engine runtime LIBRARY: **198 PASS, 0 FAIL/ignored/filtered**, exit0.
- Strict all-target Clippy default and native, fmt and diff check: exit0.
- Empty-target exact-source standalone `cargo test --offline --locked -j2 -p
  coglet-runtime --lib code_recovery::tests -- --test-threads=1`: **4 PASS,
  0 FAIL/ignored, 161 filtered**, exit0, initially absent target. Start
  11:37:00.976128Z, end11:40:10.244369Z on 2026-11-29. This includes building
  the actual validator prerequisite from current sources, with its executable
  selected from Cargo's compiler-artifact receipt. It does not assume package
  binaries were built by `--lib` or that the unit executable lives in debug/deps.
- `genuine_historical_roots_and_successors_recover_through_current_patches`:
  real signed Git root5 -> patches7/8, and root5 -> real signed successor6 ->
  patches7/8; original-store handler/WAL reopen, exact history/status/generation,
  and byte-identical original WAL after authentication. Historical artifacts are
  locally provisioned; this is NOT old-wire admission.
- `overwritten_historical_root_and_intermediate_must_still_authenticate`:
  independently corrupt root/intermediate retained bytes later overwritten by
  patches, signatures and actual retained bundles. Both must authenticate even
  when final live code remains valid; clean controls recover.
- `mixed_history_refuses_wrong_pins_missing_artifacts_and_patch_ambiguity`:
  validly signed wrong router/target, broken historical predecessor, stale signed
  patch base/generation, wrong patch router/target, mixed ref+patch, late legacy
  successor and missing retained intermediate artifact refuse.
- `changed_history_during_real_artifact_validation_is_refused`: a bounded local
  wrapper pauses before exec of the REAL validator. While validation is actually
  in progress, another owner applies signed patch9. Releasing the validator
  produces exact `installed code changed during recovery validation`, retains
  generation9, and a fresh recovery succeeds. No production fault switch or
  synthetic validator verdict.

These tests qualify handler/WAL authentication, not daemon process death or
native guest execution. The already retained actual changed-Wasm/native/SIGKILL
proof remains separate in `adr0031-c-528b689.md`.

## Findings repaired and retained

First scoped independent review sa-0-f637e8d4 requested changes on f60c946:
unit tests assumed a prebuilt adjacent helper. Current-source locked/offline
OnceLock build + Cargo executable receipt fixes it; both initially empty-target
runs pass without a prebuild command. Old logs are under `pre-review/`.

The subsequent full library run observed an existing manage-control test race:
164PASS/1FAIL, original `RuntimeService::open` collided with handler startup
recovery's legitimate WAL ownership. Raw failure/status is preserved under
`startup-race/`, not erased or presented as stability. Both affected fixtures now
complete local provisioning BEFORE constructing DeviceHandler, so no competing
startup owner exists during seeding. No production locking or timeout relaxed.
Fresh complete libraries then passed as above; this local failure was not a
required-hosted-check rerun or quarantine clearance.

Independent separate-session scoped review sa-0-1c669fba explicitly APPROVED
exact3f38f10. It independently inspected the diff, counted165/198 passing test
receipts and reviewed helper build, history-change barrier and seeding order.
It did not run concurrent Cargo or claim completion of the then-running final
empty-target test; that terminal result was independently reaped by this worker.
Prior reviewer additionally ran actual patch-root `manage_install_iroh`2 tests
EACH default/native successfully at production-identical f60c946 (reported
reviewer evidence, distinct from this worker's independent library executions).

## Remaining original work

NEXT C: original preinstall queued revoke/expiry/cancel terminalization and
watermark persistence through lifecycle/key changes. Existing authority test
still asserts queued after revoke/expiry/replace (device_lifecycle:2908), so this
is a real remaining gap, not an already-passing terminalization claim. Preserve
unknown-clock uncertainty, original immutable admission and WAL-first installed
receipt reconciliation. Do not repeat B4 or mixed-root setup.

D deletion/lock closures and E complete final inventories/real conformance,
required exact-head CI, whole-card independent review and native merge queue
remain open. No merge/deploy/acceptance waiver.

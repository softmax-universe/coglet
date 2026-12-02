# C: retained terminal preinstall authority outcomes

Source **ff403d5916490c2f35ada78cb576a66253d80b73**, parent91fa8b590a7e7676fb5e9f5b16dfb7dc68338d01.
This closes preinstall queued expiry/revocation/stale-pin terminalization, NOT all C,
whole-card acceptance, required hosted CI, or landing. PR235 stays DRAFT/no deploy.

## Behavior and custody

Under the same Authority mutex/IMMEDIATE SQL writer, read the exact original,
prove no installed runtime, authenticate retained patch bytes, then sample trusted
time and original authority/pins. Permanent loss records failed permission_denied
in the original immutable audit+receipt transaction. It creates no staging,
watermark or private WAL. Missing/rollback time, storage failure or unknown WAL
custody leaves queued. Sample/recheck after actual candidate validation as well.
Installed reconcile_installed is unchanged: original WAL receipt precedes fresh
application authority. Terminal preinstall retries and public receipt disclosure
still require original authority; new delegation pins cannot resurrect old work.

New tests cover expiry before work, during absence and validation, stale pins,
revoked delegation, missing/rollback clocks at both boundaries, installed/unknown
custody refusal and audit INSERT followed by receipt-update failure rollback.
The real encrypted receiver admits an original queued operation through a genuine
SQL completion failure; after handler retirement/original-store reopen it records
the original failed outcome. Exact signed bytes/digest/scope/pins/audit survive;
receipt/install disclosure remains denied; renewed authority permits only a new
higher-generation root. This is handler/SQL proof, NOT cogletd death/native guest
proof. Existing daemon/changed-Wasm/mixed-history evidence stays separate.

## Actually executed on this Linux worker

Raw logs and SHA256/summary rows are in `adr0031-c-terminal/manifest.json` and
its sibling files. These commands returned exit0 after the fixes:

- `cargo test --locked -p coglet-proto --no-fail-fast`:
  **140PASS/0FAIL/1ignored/0filtered**,35 outer summaries. The ignored child
  patch_crash_child is explicitly invoked by the parent process-death test; its
  kill-point output is retained separately in rawlog, not added to PASS totals.
- `cargo test --locked -p coglet-runtime --test device_lifecycle hub_receipt_preinstall_`:
  **3PASS/0FAIL/0ignored/42filtered**.
- Same with `--features native-engine`: **3PASS/0FAIL/0ignored/73filtered**.
- `cargo test --locked -p coglet-runtime --lib`: **165PASS/0FAIL/0ignored/0filtered**.
- `RUST_TEST_THREADS=1 cargo test --locked -p coglet-runtime --features native-engine --lib`:
  **198PASS/0FAIL/0ignored/0filtered**.
- `cargo clippy --locked -p coglet-proto -p coglet-runtime --all-targets -- -D warnings`;
  native runtime equivalent with `--features native-engine`: both PASS.
- `cargo fmt --all -- --check` and `git diff --check`: PASS.
- Build default manage_preinstall_peer then actual Python
  `manage-preinstall-conformance.py --installed --tail --scratch <workspace> --output <workspace>/c-terminal-common.json`:
  **50PASS EACH reference/mock,0skip**; full `cargo test --locked -p coglet-mock`:
  **48PASS/0FAIL/0ignored/0filtered**,9summaries.

No source changed between this final execution chain and ff403d5. Commands and
terminal exits were observed directly; raw logs contain Cargo target paths and
individual results. Collection script only copies/hashes/parses real artifacts.
This is not a fresh complete runtime PACKAGE or workspace/crossarch execution.

## Failures retained, not relabeled

- Initial new test had compile errors (Value qualification/private op.id), then
  executed RED on old production Authority(PermissionDenied) instead of terminal.
- Old unit and two recovery expectations assumed queued after proven expiry;
  migrated with no-effect, original-byte, nondisclosure and reopen checks intact.
- First complete proto attempt after that migration exposed immediate quarantine
  emptiness after RESET: one leftover original transfer before cancelled future
  destruction. The caller's RESET is not a receiver-drop barrier. Test now yields
  under a five-second cleanup watchdog for natural original-transfer cleanup;
  no sweep/removal/request retry or production timing change. Subsequent COMPLETE
  proto run passes. This local failure was not a required hosted-check failure;
  no hosted stability/CI clearance is inferred. All earlier failing logs retained.

## Independent scoped review

Separate execution/session `sa-0-0d4955e0` independently inspected exactff403d5 and
parent, specs, callers, transactions and disclosure paths: **APPROVE**,no blockers.
It read raw execution evidence and explicitly did not rerun heavy tests. Its
scope is only this five-file authority/test delta, NOT final ADR0031 approval.
Exact remote branch and PR readback confirmed ff403d5 OPEN+DRAFT; only
GitGuardian success was visible, not required-CI clearance.

## Single next C gate

Implement original queued preinstall `hub.cancel` through production receiver,
with durable cancellation-intent ID custody, original actor/ticket/target+method
authority, same SQL writer/absence/collision checks, atomic cancelled original
receipt+audit, immutable retries, and no private namespace. Current code routes
hub.cancel to manage_control which requires installed setup, and
receiver_cancel_request handles only WAL receiver.operations, not PatchStore.
Do not borrow WAL receiver_cancel as a preinstall proof or restore Git control.
Inspect Authority boundary_core and retained cross-method-ID rules before
choosing the cancellation ledger seam. Test actual encrypted queued cancellation,
foreign/unknown IDs, changed cancel intent, terminal-original refusal, concurrent
completion, original-store reopen and fresh authority; no spec expansion.

Then map generation lifetime against actual supported local reprovisioning APIs
(no wire uninstall/key-rotation method currently exists), preserving the durable
watermark rather than fabricating an API. D original forbidden grep/dependency
and complete lock closure, E complete final gates/current CI diagnosis/whole-card
exact-head independent review/native merge queue remain OPEN.

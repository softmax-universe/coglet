# ADR0031 B3 actual daemon/CLI restart and cancellation

Source `03a25d6dc21add4bf8e0dcfe49c86c248e8799be`, parent
`bda41a172d3edbfdf1dd34569050007ab1ec1333`; Linux worker-a3.
PR235 remains OPEN+DRAFT, no merge/deploy. Original acceptance unchanged.
Raw logs: `adr0031-attach-03a25d6/` adjacent to this file.

## Executed B3 qualification

`cargo build --locked -j2 -p coglet-runtime --features native-engine --bin cogletd`
precedes tests; external daemon must not be a stale nonnative binary.

`cargo test --locked -j2 -p coglet-cli --test operator
cli_attach_actual_daemon_sigkill_restart_original_results_and_cursor -- --exact
--nocapture`: PASS1. This is actual CLI subprocess -> same-UID Unix socket ->
reference Kernel/Service -> encrypted iroh -> native cogletd, not MockHub/device
fixtures. The existing real local deployment builds/signs a patch, installs and
starts it. Explicit admin pause/step is setup only.

Assertions: actual WASI stdout/stderr bytes; real committed record, exact guest
code hash and nonzero compute; SIGKILL/reap; original WAL reopened (not copied);
fresh authenticated reconnect; persisted explicit pause, original local read and
tail responses unchanged; fresh tail at consumed cursor never rewinds/skips;
exact WAL records/state unchanged over restart observations/cancellation. Only a
later explicitly invoked guest step produces the new suffix, with original
consumed cursor and file offsets7 for both log paths.

Cancellation cases are distinct:
- Actual CLI original tail is observed committed QUEUED using a read-only SQLite
  connection. Trusted policy retirement must cancel/deny within2s, before its
  original5s deadline. Reprovision cannot revive the purged original or disclose
  any result. This is cancellation at admission, not proof runtime credit had
  already been granted.
- A separate actual daemon tail is cancelled at the production pre-credit
  callback after request write/permit reservation. Join acknowledges sender
  abort only. A subsequent real bounded observation completes, then two fresh
  tails hold simultaneous first-credit callbacks at a barrier and both return
  exact prefix/cursor. This proves both transfer permits recover, not merely
  that one fast tail succeeds.

## Discovered failure and repair

First complete CLI+hub run: historical-path denial returned unavailable instead
of permission_denied (`b3-cli-hub-full.log`). A raw encrypted peer reproduces
STOP_SENDING racing first-credit write after it sent a complete typed rejection:
`tail_retains_early_typed_refusal_when_credit_is_stopped` RED with
`sending stopped by peer: error 1` (`b3-tail-refusal-red.log`).
Tail transport now recovers only a matching schema-valid ERROR followed by FIN,
under the existing deadline/grace, using the existing strict upload-rejection
reader. No partial bytes, early success, wrong correlation or trailing response
can pass it. No production timeout inflation. Full boundary target5PASS and final
full CLI+hub185PASS/0FAIL/3ignored/0filtered,47 summaries,exit0. Strict CLI+hub+proto
all-target Clippy with `-D warnings`, fmt and diff checks PASS.

Other retained fixture refinements: first restart correctly reported paused,
not the test's running assertion; a short caller wait can return queued before
its finite worker terminalizes, so exact retries wait for terminal under a
separate3s watchdog; abort alone does not mean receiver drain, so the test awaits
a subsequent actual observation before the two-permit barrier. Failed raw logs
remain, not stability claims or erased retries.

Independent separate session `sa-0-7cd13d02` APPROVE exact03a25d6, scoped B3 delta
only; independently verified HEAD/diff and reran the existing STOP regression
binary PASS1. NOT whole-card approval or independent full-suite reproduction.

## B4 fixed-source package inventories

- `cargo test --locked -j2 -p coglet-proto --no-fail-fast`, watchdog600s:
  2026-11-29T07:29:09Z..07:29:58Z, exit0,138PASS/0FAIL/1ignored,
  35 summaries,0filtered. Ignored patch_crash_child is explicitly invoked by
  ordinary patch_process_death_retains_exact_original_custody.
- `cargo test --locked -j2 -p coglet-runtime --no-fail-fast`, watchdog900s:
  2026-11-29T07:30:05Z..07:32:13Z, exit0. Top-level package399PASS/0FAIL/
  3ignored,45 summaries,0filtered; separately one explicitly selected native
  operational child PASS1/21filtered. Aggregate raw summaries400PASS/0FAIL/
  3ignored/21filtered,46 summaries. Ignores: compiled Swift face integration,
  m1_retry_crash subprocess helper (ordinary tests invoke it), Python duplex sim
  explicitly run by hosted rust.yml. No claim those external lanes ran here.
- Full serial native runtime PACKAGE was started at07:32:22Z on unchanged03a25d6
  with `RUST_TEST_THREADS=1 timeout 900 cargo test --locked -j2 -p coglet-runtime
  --features native-engine --no-fail-fast`. IN PROGRESS at evidence preparation,
  not green. Original working clone/head remains unchanged during inventory;
  this docs-only evidence is published from a separate shared clone, never a
  concurrent Cargo target. Recover terminal outcome before edits/claims.

## Current retained CI evidence

Fetched exact bda41a1 terminal job logs via jobs/<id>/logs, not a whole-running
workflow download. Sweep fc67c1e0 acknowledged. Python141263267403 shows visualizer
browser assertions expecting runtime.debug_step while actual is manage_step.
Macos141263354930 shows native HubNativeConnection enrollment CancellationError;
its downstream missing visual snapshot/artifact reports are not isolated causes.
Softmax gate141266343549 is retained. Transform publication141263356676 failed
feature-only `cargo test --locked -p coglet-hub --features r3-qualification --test
build --no-run --message-format=json` with seven hidden compiler diagnostics;
inspect/reproduce exact feature command, do not infer a default-build defect.
Source inspection finds stale repository/source_commit/git calls in
`tests/build/r3_live.rs`; this is a hypothesis until decoded compiler repro.
Rust-core141263832375 failed prerequisite success/failure/skipped aggregate, not
an independently diagnosed compiler error. No hosted clearance for03a25d6.

B4 native inventory/common regression, all remaining C/D/E and final exact-head
whole-card review/required hosted CI/native merge queue/main ancestry remain open.

# ADR0031 current-head diagnosis (run33262)

Source bcd9b8ca133f0d76a7b2b4c000767930c9b150fc, same branch, clean. PR235 OPEN DRAFT. No source change, new build, queue, deployment, or acceptance clearance in this run. Fresh main AGENTS read; one existing fixed-source native qualifier retained.

## Actual native inventory failure

`integration-main/current-gates/runtime-package-native.log`: shadow_turn::code_cut_same_step_publishes_distinct_receipts FAILED at tests/support/shadow_turn.rs833. Original operation09 terminal invalid_argument (Router code application refused), not applied. No full package outcome yet.
Read-only source diagnosis (independent sa-0-723ad1fb): initial setup adds config.json and memory/seed.jsonl (shadow_turn.rs392). Replacement env.bundle(2,Some(&old),&[]) at826 hashes only manifest.json/bin/step.wasm/build/provenance.cbor (device_lifecycle.rs495-560). manage_patch.rs clones live code, retains unspecified files, then rejects mismatching signed revision before executable checks. Production checks must remain unchanged. After producer joins, correct fixture to calculate merged candidate OR explicitly delete the two omitted files then re-sign sorted changes. Retain malformed-patch negative (unchanged pin/no archive), applied positive and same-step distinct receipts before/after restart. Source-grounded diagnosis, corrected path not yet executed.

## Hosted rust-core exact bcd

Job141512269257/run46315138040: strict_tests.rs390 module oracle fails actual=true/oracle=false on https://host/a%0a:z. Hosted Git2.56.1; local Git2.43.0. Parser explicitly pinned historical2.43. Independent sa-0-9801e9a4 reproduced local2.43 fsck acceptance and inspected upstream commit8430b438f628f2f0df08622a550e750158167f28 (normalizes whole URL before LF check, present2.44+). Proposed TEST-only split version-sensitive fixture, unconditional historical parser expectation plus explicit independently known versioned oracle expectation; retain all URL/command/path security negatives. No blanket skip or production relaxation. Needs own exact execution/review after join.

## Hosted macos exact bcd

Job141510335469/run46315138022: controls common-wire scenario semantics finished but mock process exit1, SDK transport.py200 EPIPE. Driver app_surface_peer.rs1058 shutdown(Both) closes read side with legitimate health pending. Independent sa-1-cc647996 and parent rerun actual SDK socketpair: Both=>BrokenPipeError, Write=>clean EOF; Both+partial=>BrokenPipeError; Write+partial=>ProtocolError EOF mid-frame. All cleanup state=closed/grants[]. Probe source+raw output included. Parent command: uv run --with cbor2 python teardown_probe.py; bare python lacks cbor2.
After join implement bounded driver half-close: shutdown(Write) once only when all outgoing/retained work complete; retain receive, stop outbound health, validate/drain through peer EOF with deadline and decoder.finish. Do NOT return immediately/drop stream, suppress EPIPE or ignore child exit. Deterministic test sends valid health AFTER observing write EOF; retain premature/truncated/malformed EOF/noEOF timeout and blocked stdout controls. Existing success fixtures must explicitly close peer output.

## Hosted Apple exact bcd

Job141510394462/run46315138007 on coglet-mini0-a: actual ENOSPC compiling wasmparser/coglet-types/staticarchive caused ready_swift and native_wasi failures. Apple gate141512794914 only aggregate failure. Read-only tailnet mini0 df available5322428KiB initially, then5321124KiB. Exact target subsequently absent; a new Runner.Worker67989 active, so NO cleanup/restart/rerun. Current job ownership changed; reattribute before any mutation. This is not negotiation failure proof, nor cleared infrastructure. macos gate downstream failures are not separate source diagnoses.

## Existing producer

worker-a3 workspace root, repo/ checkout. run_current_gates.py PID1107648 (launcher1107601), native Cargo1107673; proc_0eb72cc125c4 unavailable to this run's process_manage, actual PIDs verified. Current log and active.json in integration-main/current-gates; status.json appears after gate exit. Starts native fullPACKAGE with --no-fail-fast serial/nocapture, watchdog7200s; then other gates only if exit0. Do not edit or launch Cargo until producer joins. Expected panic text alone not FAIL. New actual FAILED above means eventual overall native exit should be nonzero; preserve full inventory, not interrupt or infer a product hang from last-line snapshots. Original remaining E/final exact-head hosted CI/whole-card independent review/merge queue are OPEN.

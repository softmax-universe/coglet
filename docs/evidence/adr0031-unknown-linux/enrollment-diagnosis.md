# Retained ADR-0031 enrollment UNKNOWN investigation (read-only)

Repo inspected at HEAD 49d8dddf87492165345e212bb6cf908674e726f4. No Cargo commands, source edits, or repository writes. Historical sources inspected with git show/diff. All paths below relative to repo unless noted.

## Conclusions

Three distinct failure boundaries must remain separate:

1. Linux D2: authenticated QUIC stream reset on the INITIAL hub.enroll request. There is a concrete fixture identity collision with process-wide scheduler admission, but retained logs lack the responder reason needed to prove historical causation.
2. Apple runtime: raw logs and historical source establish QUIC connection establishment timeout BEFORE Session construction, enrollment, schema checks, Authority, or WAL. These are NOT Session::connect failures (that API is not present). Loopback fixture repair is already landed, but actual Apple qualification is still needed.
3. Swift native enrollment: CancellationError during enrollment after less than one second, not the 30-second watchdog expiring. No helper/mock stderr or cancellation-origin trace is retained. Cannot attribute to the Linux scheduler or Apple runtime connect timeout.

## Exact retained evidence

- docs/evidence/adr0031-d2-parallel-failure/runtime-default.command:1 = `cargo test --locked -j2 -p coglet-runtime --lib` (parallel libtest default, not --test-threads=1).
- Same directory/runtime-default.log:314-315: panic manage_control_tests.rs:517:46; `TransportError("stream reset by peer: error 1")`; :321 = 166 passed / 1 failed / 0 ignored / 0 filtered. :60-61 show alias and canonical manage controls both passed; tail also passes at :301.
- Same directory/isolated-reset.log:5-7: same patch test passes alone, 166 filtered, 3.92 seconds. This does not diagnose or close the failure.
- docs/evidence/adr0031-ci-40653/ci40653-apple-runtime.log:658 explicitly runs `cargo test --locked -p coglet-engine-wamr -p coglet-runtime -- --test-threads=1`. :1193-1212 records four `timed out` unwraps: installed patch source :362:61; alias and canonical :84:61; tail :83:61. :1221 = 151 pass / 4 fail / 0 ignored / 0 filtered.
- docs/evidence/adr0031-b4-0a6b737/apple-runtime.log:646 same serial command; :1181-1200 same four sites and timeout text; :1209 = 151 pass / 4 fail. They occur on underlying `device.connect(hub.addr(), ALPN).await.unwrap()` in historical 40653b2f/3c576 source, NOT request(enroll).
- docs/evidence/adr0031-b4-0a6b737/macos.log:1861-1872: actual native test command and SOFTMAX_HUB_HELPER/SOFTMAX_MOCK_HUB/SOFTMAX_REQUIRE_HUB_TESTS=1 environment. :1896-1898: `testHubConnectionTestsEnrollDropOfflineAndRecoverAgainstCogletMock` catches `CancellationError()` at historical HubNativeConnectionTests.swift:77, test duration 0.780 seconds. :1903-1908 = four tests, one failure. Earlier :994-1003 native test was SKIPPED without executables, not an earlier native pass.
- docs/evidence/adr0031-b4-6563202.md:60-75 honestly identifies underlying connect boundary and landed loopback repair 7c8eb0f791ec1aaedd4e5d1075c383c9d2ae2001; explicitly says Linux invariant failure with old builder proves unwanted interface advertisement, NOT reproduction of macOS firewall behavior. Apple rerun required.

## Fixture / identity / schema inventory

Current crates/coglet-runtime/src/manage_control_tests.rs:
- production_manage_control_current_hash_scope_and_wal_reopen (:54) calls exercise_manage_control(false).
- production_manage_alias_original_delegation_canonical_receipt_and_wal_reopen (:59) calls exercise_manage_control(true).
- Both helper invocations use identical hub/device/coglet signing seeds [61;32]/[62;32]/[63;32] (:65-67), foreign [64;32] (:70).
- production_installed_patch_cas_private_files_and_interrupted_sql_mirror (:361) repeats those SAME seeds (:363-368).
- All three therefore share exact (local,peer) scheduler keys in each direction despite separate tempdirs, UDP ports, Authority databases and WALs. Changing correlation IDs or coglet IDs alone would not fix this.
- Each is a multi_thread tokio test with two runtime workers. Separate fixture runtime instances do not isolate the process-global registry.
- All three enroll with method hub.enroll, target null, correlation_id `"01".repeat(16)`, invite null, versions ["2.0"], timeout_ms 10000 (:222-226 and :515-519). Enrollment mock returns selection 2.0, device ctx.peer, hub ctx.local (:30-40). No alias is sent before this enrollment completes.
- Canonical grants: hub.receipt/manage.pause/manage.read/manage.write (:111). Alias delegation preserves debug.pause/debug.read/debug.write (:112-115), but actual initial alias operation is debug.write only AFTER enrollment (:227-240). Installed-patch grants are hub.receipt/manage.patch/manage.read/manage.write (:409).
- Tail test production_tail_wait_credit_cursor_chunks_paths_and_revocation uses DISTINCT seeds [71;32]/[72;32]/[73;32] in manage_tail_tests.rs:63-67. Its Apple connect failure is independent of the three-fixture [61]/[62] collision.
- Current request schema: spec/messages/hub.cddl:51 (offer/invite), :72-74 (context and complete enroll request), :118 (enroll result). spec/messages/common.cddl:16-19 defines version-offer/selection. Frozen hub-1.0 counterpart spec/frozen/hub-1.0/hub.cddl.frozen:63-64,98. Generated JSON rule names are hub-request / hub-frame / hub-enroll-result.
- transport.rs:673-713 validates reply rule, original correlation, actual authenticated device/hub and offered selection. Current fixture enrollment matches these shapes by inspection; no evidence of historical schema failure is logged.

## Scheduler mechanism and limits

crates/coglet-proto/src/scheduler.rs:56-82 retains a process-wide registry by exact (EndpointId,EndpointId), including up to 60 seconds of rate history after disconnect. :84-94 caps streams=16 and unclassified=2. :116-120 caps enrollment=32/minute; three one-shot fixtures do not alone exhaust that rate. :105-113 treats enrollment as bulk (is_control is only stop/cancel/health/receipt at :138-142); manage.patch/tail_log have a separate two-stream cap but this cap does not explain an INITIAL enroll failure.

transport.rs:767-779 accepts streams and calls scheduler.classify before spawning respond. If the two unclassified slots are already held, classification failure drops incomplete StreamGuard; :325-330 resets send and stops recv with code 1. Thus three independent fixtures sharing endpoint identities can deterministically be forced to cause this exact class of reset, if two classifications are held before admission. Actual libtest scheduling is nondeterministic; logs do not show which classification/admission/read-frame branch fired.

Important discrimination: responder classification.admit exhaustion at transport.rs:819-833 returns a typed retryable resource_exhausted reply, unlike the preclassification code-1 reset path. Other respondent failures also produce code 1: the initial frame read has a two-second timeout (:794-797), malformed/schema/identity reply failures propagate, handler task cancellation/panic can drop guards. respond suppresses its Result at :942-945. Raw code-1 is not sufficient to choose among these branches.

`git diff 8094c1da9c92784d10515b26b3bac286a993a64a HEAD -- crates/coglet-proto/src/transport.rs crates/coglet-runtime/src/manage_control_tests.rs` was empty: cited current code matches the retained D2 reset source for these files. Scheduler's later 1243eac delta only renamed the old git streaming counter and removed retired Git methods, not this enrollment classification mechanism.

## Enrollment ordering does not fit these observed failures

transport.rs:932-936 selects the server version before enrollment reply write/FIN; caller request :429-442 reads/checks terminal reply plus EOF before selecting itself. manage fixtures await that complete enroll request before reverse manage operations. A reverse preselection request would get typed unauthenticated (:847-855), not explain the initial hub.enroll reset. Apple runtime never reached enrollment at all. The known concurrent-stdout/harness enrollment-reply barrier lesson should not be used as a diagnosis here.

## Swift cancellation: bounded unresolved seam

Current and 3c576 HubConnection.swift are identical (git diff empty). connectOnce :136 and :158 use Task.checkCancellation; :148 lifetime callback and :173-175 onCancel finish with CancellationError; signOutOnce :270 and stop :283 can also finish the active command that way. Native fixture calls enrollOnce without a lifetime or custom authorization; expected external enrollment cancellation is the 30-second watchdog (HubNativeConnectionTests.swift:75-81). Failure duration 0.780 seconds rules out that watchdog normally reaching its delay, but does not identify an unexpected task cancellation or stop/signOut call. mock stderr is sent to null at :48; no phase/origin trace survives. Preserve UNKNOWN and instrument original-command UUID/generation/phase without invitation or secret material.

## Exact bounded next reproducer / repair plan (not executed here)

A. Linux inventory reproduction on frozen source, separate private target:
`cargo test --locked -j2 -p coglet-runtime --lib device::manage_control_tests:: -- --test-threads=3 --nocapture`
Run same built binary with --test-threads=1 as scheduling control; retain per-attempt exits and all three exact names, not only a passing retry. A fixed finite repeated concurrent run can measure frequency but cannot prove historical cause.

B. Deterministic mechanism proof in an authorized disposable copy/test-only patch: construct three authenticated Session pairs with identical [61]/[62] keys; insert a test-local barrier immediately AFTER successful scheduler.classify and BEFORE respond admission. Hold two successful classifications, send the third actual valid enroll frame, assert exact code-1 reset and no Enrollment handler call on the third connection. Release held slots and verify controls. Repeat with three fixture-specific deterministic hub/device identities: all three independent fixtures must enroll. This proves the suspected collision mechanism without sleeps, rate inflation or scheduler weakening. Add a separate same-identity reconnect control to preserve intentional shared-budget semantics.

C. Potential narrowly scoped source repair: assign unique deterministic endpoint keys to canonical, alias and installed-patch fixtures. Retain identical identities within each fixture's reopen/reconnect sequence. Do NOT change production scheduler limits, enrollment timeouts, alias acceptance, negative assertions, or merely serialise the suite. Need mechanism RED plus repaired full parallel default/native library and exact Apple runs before claiming closure; historical logs remain retained and causal attribution must be labelled if not directly observed.

D. Apple runtime: exact frozen-host run of existing `cargo test --locked -p coglet-engine-wamr -p coglet-runtime -- --test-threads=1`, or narrowly all four device::manage_ tests first. Compare old builder versus already-landed 7c8eb0f loopback-only builder using same host/settings, record advertised public socket addresses plus connect/accept phases and iroh timeout/error (no secrets). Do not conflate a current pass with proof of old firewall cause.

E. Swift native: use exact macos.log native command and three supplied env vars; retain helper/mock private stderr securely (redact invitations, never publish bootstrap). Add ordered markers at native test start, enrollment Task creation, Task.isCancelled before connectOnce entry and before identity/start, each finishReconnect call origin and command/generation, and watchdog firing. Verify original enrollment success/persistence, explicit reconnect, offline recovery and same-link restart, not merely helper readiness. Reproduce with barriers if origin reveals a callback/stop race. No justified production repair yet.

## Tool limitations

Directory-wide search_files ignored retained .log contents; exact file paths worked and all raw files were available. Arbitrary Python via terminal -c and execute_code was blocked by unattended approval policy; switched to read_file, exact-file search and read-only git commands. No test was run and no historical cause was falsely closed.

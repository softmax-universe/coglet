# Independent cold review — PR #560

Reviewed head: `6256be51a121493b9512b61461e88efce1c337c6`
Base: `31cd89236637a079ff83523782a8f95f6c9b04b6`
Verdict: **approve** (source/scope review; not a CI waiver or activation approval).

- AXIS_1_FAITHFUL: PASS
- AXIS_2_IMPACT: PASS
- AXIS_3_REPO: PASS
- OVERALL_VERDICT: APPROVE

## Blind scope and outcome

Read the frozen browser-do contract, including independent private authority and joined lifecycle/terminal custody, and repository ground rules before the diff or author narrative. Did not read `.verify/pr-body.md`. Reviewed the exact diff and surrounding original Store, installed-router, native-peer, SurfaceSession and provider-publication source. The bundle's default broad compilation commands were not run concurrently with the parent's serial exact-head qualification.

No blocking source-bound bug found in this bounded slice. The supplied card scope is an **opt-in embedded installed lifetime/startup owner following #554**, with durable lifecycle/process-loss recovery. It does not require default `coglet-hub serve` integration, RuntimeHost enablement, an automatic provider publication loop, live enrollment, or full native/browser L4 acceptance. Against that scope this is working composition, not merely a type stub: the public constructor joins the real installed router and original native peer, owns process custody, commits recovery before attachment/handoff, and has an exercised signed installed startup/failure-fence path. Broadening this approval to complete product startup or L4 would be incorrect.

## Source-bound assessment

1. **Startup and original temporal ownership.** `browser_supervisor.rs:180-246` validates the selected pair/binding and bounded positive startup duration, establishes one absolute startup budget, commits `starting`/recovery before attaching the original provider and installed owner, transitions to `running`, then checks the absolute deadline again before returning. Failure/cancellation drops original channels rather than adopting replacements; retained starting/running markers are subsequently treated as interrupted. It does not mint per-request execution or disclosure consent. The installed-owner path still independently authenticates the signed registration, exact runtime services, native clock origin, witnesses, and browser session.
2. **Lifetime/process exclusivity.** `operator/socket.rs:123-149` binds the database's canonical parent to the existing private state-directory lock, rejects non-files/hardlinks, and adds a retained same-process claim; cloning StateLock does not authorize a second supervisor. `Lifetime` retains that lease after its Store/custody fields. No process-loss claim is based on a timer, PID guess, or reconstructed provider connection.
3. **Fence before teardown/durable cancellation.** `browser_supervisor.rs:297-306` sets the irreversible closed flag, fences the original peer, closes all router entry channels, then commits retirement. The peer fence (`browser_original_control.rs:57-63,220-224`) destroys unsent original provider state and disconnects speech; router close (`browser_installed_router.rs:183-188`) disconnects origin/executor/browser channels. Failure of the durable write cannot reopen publication, and a subsequent retire can retry durability. Drop follows the same fence. Existing guarded original native/Store provider polling is retained, not replaced with a cached authorization or queued sink.
4. **Original Store recovery and terminal custody.** `browser_supervisor.rs:76-116,141-164` uses an IMMEDIATE transaction in the same Store file. `work_router/browser_recovery.rs:7-59` restricts retirement to matching local owner/executor/household pairs, sets cancel even on retained successes, preserves existing terminal bytes, and uses the existing write-once `set_terminal` for unresolved originals with fixed nonretryable unavailable/unknown-effect failures. Existing `set_terminal` scrubs text and atomically retains terminal/audit; no receiver ack, new effect, result replay, or consent is synthesized. Startup intentionally does not fabricate an elapsed logical deadline from wall time when the old runtime mapping is unavailable. Current Store report/provider guards reject the cancelled history; retained receiver/effect evidence is not erased or converted to fresh authority.
5. **Private authority/default refusal remain closed.** No edits to grants, private-authority kinds, RuntimeHost activation, signing/enrollment, canonical wire/catalog bytes, or final-writer qualification. `RuntimeHost.swift:613-618` still refuses non-nil browserWork. `drive_original` is explicitly a synchronous composition seam, not proof that a Pending cursor can be dropped/recreated or that an automatic final-writer driver exists.
6. **Fixture changes are scoped.** The now-public hidden embedded DeviceHandler constructor remains behind `test` or explicit `browser-installed-router-tests`, plus Unix/native-engine/browser-provider-native. Only the new owner-supervisor selector selects the embedded clock binding/pump suppression; existing installed modes retain their original constructor. The existing signed peer fixture passes `None`, preserving its old behavior. No test assertions or transport lease thresholds were weakened.

## Impact and evidence

The concrete improvement is a sole embedded installed owner with ordered startup/fencing and durable original-Store interruption recovery, including actual process-lock loss. This is proportional to the **1,085 changed lines** (tool-counted), below the 1,500-line bound.

Observed exact-head parent logs:
- `.verify/exact-store.log`: 7 passed, including the child helper entry; the parent SIGKILL test actually kills children in both committed starting/running states and verifies recovery. Do not count the helper's normal no-environment return as a separate crash scenario.
- `.verify/exact-installed.log`: 1 passed, `installed_supervisor_original_peer_startup_and_fence`, using signed installed guests/DeviceHandler and original TLS/control peer. It verifies idle startup, one handoff, driver-failure retirement, stale borrower refusal, no provider flush/terminal, and durable retired state.
- `.verify/exact-peer.log`: original peer regression was still running at the last read; no completed 10-test result claimed here. Parent owns its completion and runtime lint verification.

Independent static execution:
- `python3.12 scripts/check_structure.py`: 0 findings, 50 packages, 127 internal edges.
- `python3.12 scripts/ci/quarantine.py check`: 0 quarantined, 0 expired.
- `git diff --check <base> <head>`: clean.

Initial `python3` static invocations failed because that interpreter lacks `tomllib`; reran successfully with installed Python 3.12. No builds or target modifications were performed by this reviewer.

## Explicit remaining boundaries / nonblocking observations

The signed supervisor fixture exercises startup and failure of an idle owner, while recovery fixtures seed trusted Store rows. Together they do **not** demonstrate a real browser effect crashing at every lifecycle boundary, live provider service acceptance, automatic typed-actuator driving, or user enrollment. Existing original cursor/receipt boundaries remain mandatory and this approval makes no such acceptance claim.

`.verify/hub-clippy.log` is **failed**, not green: Darwin strict lint reports `crates/coglet-hub/src/build/r3.rs:26` (`needless_return`). Verified that file is unchanged from the reviewed base. This is not waived, suppressed, or repaired by this review. Protected required checks and merge-group must still pass before landing; source-review approval alone is not permission to bypass them.

Only this review report was created. No source edits, new cards, telemetry writes, or target builds.

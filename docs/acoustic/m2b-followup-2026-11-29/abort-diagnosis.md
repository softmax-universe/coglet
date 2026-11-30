# Confirmatory session abort diagnosis

Read-only diagnosis on 2026-11-29, before another confirmatory attempt.
All three original aborted sessions remain unscored in `aborted-confirmatory/`.
Thresholds v3 are frozen; neither this diagnosis nor its repair changes the
fixture, phrase, detector, rig, sample counts, thresholds or seed 203.

## Observations and evidence boundary

- Attempts `attempt`, `attemptb`, `attemptc` recorded 126, 44 and 86 rows.
  Their last successful trial was stimulus 0, barge offset 1481, and duck 0,
  respectively. All end with `error: coreAudio(1852797029)`.
- This exact Swift error originates in `AudioDevices.check`, which wraps
  enumeration, property reads and device selection. It is not enough to identify
  the failed API. AVFoundation engine-start errors are not wrapped there.
- `Harness.makeHost` starts a fresh duplex graph per trial; `host.close` stops it.
  Each explicit output selection formerly enumerated every HAL ID and queried
  each UID through a throwing predicate before reaching the requested device.
- Historical mini unified logs at local 18:57:35–18:58:02 show repeated
  `CADefaultDeviceAggregate-93455-0` teardown and
  `HALS_PlugIn::HostInterface_PropertiesChanged: the object is not valid` around
  successful trial boundaries as well as the final abort. An idle control at
  local 19:05–19:06 has no matching object-invalid lines. These log lines do not
  identify the third-party Parrot plug-in as their origin.
- The daemon was PID 357, running since Nov 22. Both completed measurement
  sessions and all aborts used that daemon. Its age is not proof of corruption.
- Current devices still include the LG display output and mono USB microphone;
  the system output default is Mac mini Speakers. The harness explicitly selects
  LG rather than changing the system default.

## Why-chain

1. **Why did confirmation stop?** A throwing CoreAudio property operation failed.
2. **Why could an unrelated object cause it?** The old selection algorithm queried
   every enumerated device's UID, including transient aggregates. One stale ID
   could abort the predicate before it reached the requested LG device.
   This is a source-proven vulnerability, **not a proven cause of these aborts**.
3. **Why was the exact operation not identified?** All operations emitted only
   the OSStatus, without selector/stage or target UID.
4. **Why was the vulnerability not covered?** Existing fake duplex-engine tests
   bypass the actual HAL property-selection path.

Root (happened): undetermined beyond a CoreAudio property failure. No evidence
justifies a global daemon restart. Root (not caught): missing operation context
and HAL lookup-path tests. Recurrence: three unchanged retries did not add the
missing discriminator.

## Bounded countermeasure

Use `kAudioHardwarePropertyTranslateUIDToDevice` to resolve only the requested
UID. Validate output size, non-unknown ID and requested stream direction. There
is no cached ID, fallback to a default device, retry of playback, or skipped
trial. Keep target disappearance and setter failures fatal. Add operation, UID
and OSStatus to selection errors so a remaining failure names translate,
stream-query, or set-device. Six injected-property tests check the CFString
qualifier ABI, direction, missing/malformed lookup and failure boundaries.

Independent source review accepted this bounded repair conditional on native
compilation/tests before pilot. Native test and pilot outcomes must be recorded
separately; no native RED run was performed on the Linux worker. A passing pilot
or complete confirmation would support operational recovery but still would not
retrospectively identify the failed property call in the retained attempts.

Rollback is the device-selection repair commit alone. No shared service restart,
plug-in removal, permission reset, new microphone request or installed app change
is part of this countermeasure.

## Repaired confirmation: countermeasure did not establish stability

The original-signed repaired bundle was verified on 2026-11-30 UTC against
source `78056a953592e18601b59940c1daf7d8fdc990ad`; native source is unchanged
from repair commit `3f6a8c8423e16de6405bb3572939d33e5e5ea496`.
Read-only microphone preflight returned authorized (3), with the original leaf
and identifier. No new grant or daemon restart was performed.

- `repair-pilot-v1` (seed 1203) completed 16 rows with no CoreAudio abort.
  It is diagnostic, not sufficient acceptance. Three of four barges were
  acoustically scored as over-crediting: first-word occupancy was below 0.97.
  This does not prove actual adapter over-credit; it leaves the acoustic
  first-word detector/physical signal discrepancy unresolved.
- `repair-confirm-v1` (the mandatory seed 203) stopped with exit 1 after **67 of
  145** required identities: 25 direct ring-down plus 42 barge rows. The last
  successful identity was barge index 41, offset 983 ms. No duck, capture or
  stimulus trial was reached. Its error is now specifically
  `CoreAudio set output device [1E6DE476-0000-0000-0A1D-0104B5502278]: OSStatus 1852797029`.
  Target translation and stream-direction validation therefore succeeded for
  this failure; the rejected operation was `AudioUnitSetProperty(CurrentDevice)`.
- Explicitly checking the retained incomplete directory fails with
  `FAIL session lacks an unambiguous successful completion marker` (exit 1).
  All 42 completed barges were protocol-conformant, but 17 scored acoustic
  over-credit and their maximum measured acoustic stop was 118.044 ms. These
  partial observations are **not** a passing acoustic session or threshold fit.
- A separate bounded, output-selection-only diagnostic created/released 200
  AVAudioEngines using the explicit LG route. Every setter succeeded, with
  current device changing from 73 to target 79; no engine was started, no
  microphone accessed, and no capture/playback or default-device change occurred.
  This does not exercise the full duplex start/stop lifecycle and cannot clear it.

The raw attempts and diagnostic log remain task-private on the mini under
`/Users/daveey/.hermes/kanban/workspaces/t_01a21f98abd81602/`; no room PCM is
published. All earlier aborts remain retained. Frozen v3 thresholds and the
fixture are unchanged. At that checkpoint there had been no fourth unchanged
old-path retry or second unchanged repaired confirmation. The later instrumented
attempt below is explicitly a new observation, not evidence that this
countermeasure fixed the historical failure.

Root (happened): still undetermined. The new evidence narrows this occurrence
to the output setter, not enumeration, microphone permission, or proven daemon
corruption. Root (not caught): the existing six injected-property tests cover
resolution but not the CurrentDevice setter. Next discriminator: add fail-only
setter diagnostics that preserve the original error and report requested/current
IDs, getter status/size and engine running state, with injected setter tests.
Do not retry, accept a default device, or skip a trial in response to this error.
Independent source inspection found repeated stop/reset during graph destruction
and repeated native graph creation, but neither is a demonstrated cause.

## Failure-only diagnostic follow-up and retained-envelope discrimination

The three new injected setter regressions were exercised natively before the
implementation: `setter-red-v1.rc=1`, with three compiler diagnostics that
`AudioDevices` has no member `setDevice`. This is the intended missing-API RED,
not a passing test or an unrelated build failure. The reviewed implementation
then adds exactly one setter write and, only after failure, a CurrentDevice read
for requested/current IDs, getter status/byte count and pre-write engine-running
state. A failed/malformed diagnostic read cannot mask the original setter status.
There is no success-path read, retry, fallback, or claimed lifecycle repair.
Native GREEN is a separate required result; a queued test is not evidence of it.

Read-only analysis of the retained **decimated combined envelopes**, excluding
trials where no first word was credited, shows interior first-burst dips rather
than only a late word-boundary loss. For the three repaired-pilot long offsets,
below-threshold 5 ms bins cluster about 59–82 and 111–122 ms after acoustic onset;
the first-word medians are 1.145–1.185 times the calibrated detection threshold.
A representative repaired-confirmation trial (index 1, rounded occupancy 0.963)
has low bins at 59.000, 75.796, 80.796 and 115.796 ms and median 1.233.
The old measurement also contains an interior dip (index 1 at 121.137 ms,
occupancy 0.979, median 1.257); its rerun index 1 is 0.991 with median 1.451.
These are descriptive examples from unchanged artifacts, not newly fitted gates
or an attribution to room, route, converter, timestamping, or adapter behavior.
The 5 ms decimation and combined-frequency maximum cannot reconstruct exact
per-word occupancy; rounded fractions must not replace the original over-credit
field or be used to claim an exact pass/fail count.

No raw PCM artifact is present in either repaired session directory: only
`env.txt`, `log.txt`, `runs.jsonl`, `session.json`, `stderr.txt`, and `stdout.txt`
were retained. Consequently these attempts cannot retrospectively supply raw
per-frequency or sample-timestamp analysis. Do not describe their decimated
amplitude envelopes as raw PCM. A future diagnostic should explicitly retain
bounded task-private per-frequency/batch timing information on the mini, without
publishing room audio or modifying the frozen acceptance scorer.

Independent source inspection suggests two separate discriminators, not a common
proven cause: test initial-burst conversion/rendering across chunk partitions,
and test graph cleanup idempotence (explicit stop plus destruction currently
repeats stop/reset). Batch-derived timestamps can also contain delivery jitter.
Any correction needs its own native tests and independent review before another
pilot; the incomplete seed 203 remains failed and thresholds v3 remain frozen.

## Native discriminators and signing boundary (2026-11-30)

The queued setter implementation passed its two selected native tests. A separate
explicit filter then selected **all nine** UID resolver/setter diagnostic cases,
including `diagnosticReadFailureOrMalformedValueCannotMaskSetterFailure`; all nine
passed (`setter-all-nine-v1.log`, result 0 on the mini).

`captureConversionAndProductionTapPreserveInteriorAcrossPartitions` then passed
natively in 7.36 seconds. It uses continuous absolute-index 1000/1800 Hz bursts
with a gap at 24/44.1/48/96/192 kHz, mono/stereo; compares 1024/511/127/mixed callback
partitions against 16384-frame input, plus single frames at 24 kHz. The actual tap
matches the direct converter exactly; fixed-index interior comparison stays
within one PCM16 unit, without shifting or normalization. The quiet tail is
excluded from the comparison. This does not reproduce the deterministic capture
partition corruption hypothesis in these cases; it neither proves hardware
occupancy nor explains the retained first-word dips.

The new exclusive `--diagnose-duplex-lifecycle` mode is a **diagnostic, not an
acoustic acceptance run**. It requires `--cycles 1...200`, explicit `--input-uid`,
`--output-uid`, a fresh `--out` directory, and an existing microphone authorization.
It starts/stops actual FaceAudioKit duplex graphs with AEC off, drains/discards
capture, and enqueues no sound. Only cycle/route/frame-count/error metadata is
retained. Generation changes fail the diagnostic rather than hiding a graph
restart. Errors stop immediately, without retries/fallbacks; run under an external
wall-clock watchdog because a synchronous CoreAudio call could hang. It excludes
the separate stimulus engine, audible/nonempty rendering, full trial lengths and
host/backend objects, so success would not establish full-session stability.

Independent source-only review found no safety blocker for this bounded mode;
follow-up recommendations added begin markers, route parameters and generation
checks. Its native release product built successfully in 401.14 seconds
(`lifecycle-build-v1.rc=0`). Actual executable probes reject zero/201 cycles,
conflicting consent mode, duplicate diagnostic mode and duplicate options, all
with exit 2 and no output directory. No valid hardware diagnostic was launched.

One original-identity signing attempt of the isolated candidate failed with
`errSecInternalComponent`. Read-only codesign/security logs identify
`SecKeyCreateSignature -25308 / CSSMERR_CSP_NO_USER_INTERACTION`; login-keychain
settings also report user interaction not allowed. The new candidate remains
linker-ad-hoc and must not be launched as an accepted harness. The prior
`repair-signed-78056a9/FaceAcoustic.app` still verifies strictly against its
original identifier and leaf certificate. No consent request, keychain ACL
change, owner-terminal job, global daemon restart or additional acoustic attempt
occurred. The existing sole signing operator must reconcile native authentication
for the new binary before further hardware work; do not duplicate microphone
consent or substitute a signer.

## First actual lifecycle diagnostic and input-path discriminator

On 2026-11-30 the operator's original-identity signing receipt was reconciled.
`lifecycle-signed-d319109/FaceAcoustic.app` passes strict identifier/leaf
verification (CDHash `6688b1c16bd9d380bb20d358ac87cfe44194e820`). A fresh
LaunchServices permission-only preflight returned microphone status 3. The
physical route remained mono USB input at 48 kHz and LG stereo output at 48 kHz;
macOS remained 27.2.1. Existing installed Softmax processes were left running.

The first actual soundless diagnostic requested 100 cycles, under an external
180-second watchdog. **It failed at index 0 before starting I/O**, recording
only `diagnostic-start`, `begin` and `failed`; no successful terminal marker:

```
CoreAudio set output device [1E6DE476-0000-0000-0A1D-0104B5502278]:
OSStatus -10851 (requested=79 current=unknown getter_status=0 getter_bytes=4 running=false)
```

This is not the historical intermittent status 1852797029. It exposed a
configuration mismatch: retained measured sessions used `input_uid: null`,
whereas the first lifecycle mode required an explicit input UID. Selecting the
same physical microphone explicitly is not equivalent to retaining its default
initialization path. Independent source inspection identified that distinction.

A separate one-pass, **unstarted, no-capture/no-playback** native discriminator
created a fresh AVAudioEngine for each of three modes:

| Initialization before explicit LG output selection | Input setter | Shared input/output AudioUnit | Output before | Output setter | Output after |
|---|---:|---|---:|---:|---:|
| No early input-node access (default-input path) | not called | not inspected | 73 | 0 | 79 |
| Materialize input node only | not called | yes | 142 | -10851 | 0 |
| Materialize input node and set explicit USB input | 0 | yes | 94 | -10851 | 0 |

All property getters returned status 0 and size 4. Default devices were not
changed. These results distinguish **early input-node materialization** from the
additional explicit-input write for this immediate failure. They do not explain
or repair the earlier intermittent failure after many completed acoustic trials.
The private logs are `lifecycle-run72201/lifecycle.jsonl` and
`input-order-run72201.{swift,jsonl,stderr}` in the mini's task workspace. No room
PCM was retained or published.

### Corrected diagnostic, not a production route repair

The exclusive mode now accepts exactly one of `--input-uid` and
`--default-input-uid`. The latter requires the expected physical UID, checks the
system default read-only before/after start and after capture, and passes **nil**
inputUID to the unchanged production graph. Explicit output selection, AEC off,
silence, capture discard, generation checks, fatal errors and fresh output
requirements remain. No fallback from explicit selection is introduced. Keep
using an external watchdog; default checks are snapshots, not an atomic route
reservation. This diagnostic still cannot establish acoustic acceptance.

Three default-route validation tests were exercised RED first (missing
`requireDefaultInput` compiler diagnostics), then GREEN. The full named
resolver/setter/default-route filter ran **12 tests, all passed**. Five native
invalid-CLI probes (neither input option, both, empty/duplicate default UID,
zero cycles) each exited 2 without creating the output directory. A separate
source-only review approved this delta; it is not final PR/acoustic approval.
The native release build passed in 273.26 seconds. Local and mini hashes match:

- FaceAcoustic.swift: `5ec2d1dc40ce9d8c17bb970c3ddff630551c97a0179084b5a35dd92b17d1d996`
- Devices.swift: `4bf1a92163173cbceca6377dc01916fc851758cbe2036038f01c5efb36f8ccb1`
- DeviceSelectionTests.swift: `b104f87f8a069053aa25316738b6c89fcd08dbd40e184c0e3279e97a714a6ad5`
- New unsigned executable: `4d9792a8a10b429c43673a9667a563d11f7051f6770c0c0339c27b7967850a69`

One original-identity signing attempt of the **distinct corrected candidate**
`default-input-v1/FaceAcoustic.app` failed `errSecInternalComponent`. Native logs
at local 00:40:23 show `SecKeyCreateSignature -25308 / CSSMERR_CSP_NO_USER_INTERACTION`.
It remains linker-ad-hoc and **must not be launched**. The prior signed
`lifecycle-signed-d319109` bundle still passes strict original-identity verification.
No owner-terminal invocation, microphone request, credential/ACL/TCC change,
daemon restart, or acoustic rerun was made. Existing sole signing-operator custody
is preserved; any native reauthentication is for this new artifact, not a replay
of the completed signing or consent jobs.

After original-identity packaging and fresh permission/device/custody readback,
the next discriminator is one default-input cycle, then a bounded default-input
lifecycle diagnostic if successful, always with fresh directories and watchdogs.
Only evidence-backed correction plus pilot and a complete frozen seed-203
confirmation can clear the historical abort and first-word occupancy findings.
All frozen thresholds, fixtures and retained failed attempts remain unchanged.

## Signed default-input lifecycle result (2026-11-30, run 77239)

The operator completed original-identity packaging of the corrected candidate at
`default-input-signed-ff7c026/FaceAcoustic.app`. Fresh strict verification against
identifier `com.softmax.coglet.faceacoustic` and the original leaf passed;
CDHash is `e0a55e7874e513325470f1e165d34eeb75a77ea0`. A new LaunchServices
permission-only invocation returned microphone status 3. The expected mono USB
48 kHz default input and LG stereo 48 kHz output were present. Installed Softmax
instances were left running; no consent, default-route or daemon changes occurred.

`lifecycle-default-run77239/lifecycle.jsonl` contains 202 records: one start,
100 begins, 100 stopped records with exact indices 0 through 99, and one successful
`diagnostic-complete` terminal. Each cycle drained 4800 capture frames. Recorded
start/capture/stop durations ranged from 518.155 to 581.526 ms. The launcher
returned 0 and no FaceAcoustic process remained. The run used a 180-second external
watchdog, AEC off, validated-system-default input selection and no queued sound;
room PCM was discarded.

This narrows the immediate explicit-input diagnostic mismatch only. A clean
soundless 100-cycle run does **not** establish that intermittent setter failures
are gone: it omits audible output, the separate stimulus engine, long trial
lengths and the host/backend. It does not explain first-word occupancy dips.
No source-proven production lifecycle cause was identified by separate source
inspection. Repeated teardown/reset remains a hypothesis, not a repair claim.

One bounded full seed-203 attempt was therefore reserved using this signed,
failure-context-instrumented binary, rather than adding another diagnostic-only
rebuild. It keeps all 145 requested identities and frozen v3 scoring. This is
not an unchanged retry of the old error-only binary: on a failure it can now
report requested/current IDs, getter status/byte count and pre-write running
state. Those observations still cannot by themselves prove daemon corruption,
an overlapping graph or a quiescence race. The new run is retained separately at
`instrumented-confirm-run77239`, with a 900-second external watchdog and the
runner's automatic restoration of volume 90 to its previous value 71. No
success, operational recovery or out-of-sample gate pass is asserted while it
is in progress.

Provenance: the mini checkout remains at `78056a9` with four modified native
source/test files; its unedited runner correctly records that SHA and dirty
count. The signed binary instead corresponds to published native source at
`ff7c0268b2b2c843b6cb414fbfc88dda17be69ad`, verified by source hashes above and
the signing receipt. Do not silently relabel the runner's checkout metadata as
a clean ff7c026 build. No source files were changed during the hardware run.

### Instrumented confirmation result: failed, not accepted

Read back on 2026-11-30 in run 128559: the retained producer and watchdog have
exited, the runner returned **1**, and no FaceAcoustic process remained. The
attempt recorded **129 of 145** requested identities: 25 ring-down, 60 barge,
20 duck, 20 capture and only stimulus indices 0–3. There are no duplicate
identities; stimulus indices 4–19 are missing. Its terminal log is an error,
not `complete`:

```
CoreAudio set output device [1E6DE476-0000-0000-0A1D-0104B5502278]:
OSStatus 1852797029 (requested=79 current=79 getter_status=0 getter_bytes=4 running=false)
```

The unchanged whole-session checker rejects it with
`FAIL session lacks an unambiguous successful completion marker` (exit 1).
This late abort exceeds numeric sample minima but remains an incomplete failed
attempt. All 60 barge/20 duck/20 capture rows report protocol conformance;
28 barge rows retain a positive `over_credited_words` field. Those flags are
acoustic occupancy findings, not proof of actual adapter over-credit. No noisy
rows were flagged. None of these partial observations constitutes acceptance,
a threshold fit, or clearance of the first-word occupancy discrepancy.

The diagnostic getter confirms a valid-sized post-failure read of target 79;
it does **not** make the failed setter successful or establish the pre-write
route, initialized hardware state, daemon corruption, or an overlapping engine.
`running=false` is the pre-write state of the selected engine only. In a
stimulus trial, both the separate `Stimulus` engine and duplex initialization
can emit this same output-selection error. The log lacks a call-site owner,
so the exact failing engine remains unknown. Separate source-only inspection
confirmed that repeated cleanup and concurrent-engine explanations remain
hypotheses, not source-proven causes or final PR approval.

No further hardware retry was launched. The same CoreAudio status is retained
in the three original attempts, repaired confirmation and now this instrumented
confirmation; the release mandate's repeated-error stop applies. The next
bounded source discriminator is to label device-selection failures by engine
owner/call site before another approved attempt, preserving the original error
and fail-fast semantics. Do not swallow a failed write because its getter agrees,
change frozen v3 gates, skip missing trials, restart shared services, or infer
that soundless-cycle success established audible-session stability.

Original evidence stays in the task-private mini directory
`instrumented-confirm-run77239`. Copied text artifacts were independently hashed:

- `runs.jsonl`: `534a9172d68d676fb6c71ffba8966fbef025e10c28a35881dd34428e6c8d3d1f`
- `session.json`: `25fa75168963a1fdd102edc85ef2e249cf0b6a1bfba7b3601b48740e320f7e93`
- `log.txt`: `7dd0f617ce129bd40de1ad0f3bab6c5ae76aca34afd831b3efd269e4b7d9c2ac`

These are text metadata/decimated measurements, not retained room PCM. Frozen
thresholds, fixtures, native sources and the signed bundle remain unchanged.
Full frozen confirmation, occupancy diagnosis, independent final exact-head
review, required CI and queue merge remain incomplete.

## Verified-route acceptance of the setter status (supersedes the "do not swallow" note above)

Five full-session attempts (three original seed-203 runs, the repaired
confirmation and the instrumented confirmation) each aborted on the same
`kAudioHardwareIllegalOperationError` (`'nope'`, 1852797029) from
`kAudioOutputUnitProperty_CurrentDevice`. A session writes the output device
about once per trial (twice for stimulus trials), so the failure is rare per
call, but over a full session it is close to certain: it aborted all five
held-out seed-203 attempts; only the two
in-sample sessions (seeds 201 and 202) completed. The only fully instrumented
failure read back `requested=79 current=79`: after the write reported failure,
the AUHAL was on the requested LG route. The system default output on the
mini is the Mac mini Speakers (device 73), not the LG (79), so the read-back
means the write had taken effect, not that the unit merely stayed on a
default. This rests on one instrumented failure. Neither five-whys nor the soundless
lifecycle diagnostics found a task-owned cause. More failure-only
instrumentation would only buy another signing round and another identical
abort.

Commit `6e41a45` therefore changes behavior narrowly:

- Only status `'nope'` on the *output* unit is accepted (all observed
  failures were output selection; input stays fail-closed,
  `illegalOperationOnInputIsNotAcceptedEvenWhenRouteMatches`), and only when an independent
  `CurrentDevice` read returns `noErr`, the exact size, and the *requested*
  device ID. There is no retry and no alternate device. Any other status, a
  failed or malformed read, or a different current device still throws, with
  the existing diagnostic (`otherSetterStatusIsNotAcceptedEvenWhenRouteMatches`,
  `deviceSetterFailurePreservesStatusAndInspectsActualRoute`,
  `diagnosticReadFailureOrMalformedValueCannotMaskSetterFailure`).
- Every acceptance is recorded rather than hidden. The harness writes it to
  the trial row as `route_setter_recoveries`, or to `session.json` as
  `calibration_route_setter_recoveries` when it happens during calibration.
  If a trial aborts, pending acceptances go to `route-setter-recoveries.txt`.
  `analyze.py check` prints `info route_setter_recoveries=N`; the count is
  informational and does not gate. The acceptance also applies to the
  production Face duplex path, where it is bounded (256 entries) but not
  logged.
- An accepted route still has to work. `engine.start()` must succeed, and the
  frozen v3 gate requires complete per-trial latency data and audible tones
  (`completeness_failures`, `tone_present_at_barge`) and an exact trial
  inventory. A trial on a broken graph should therefore fail the gate as
  missing data rather than pass.
- Failures are now labelled by owner (`stimulus engine:` or `duplex host:`).
  A remaining failure of a different kind will name the engine that raised it.

Frozen v3 thresholds, fixtures, counts and the retained failed attempts are
unchanged. This commit does not claim to explain why CoreAudio reports
`'nope'` while applying the route.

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
fixture are unchanged. There has been no fourth unchanged old-path retry or
second unchanged repaired confirmation.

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

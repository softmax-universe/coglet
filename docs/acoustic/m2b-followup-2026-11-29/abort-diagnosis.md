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

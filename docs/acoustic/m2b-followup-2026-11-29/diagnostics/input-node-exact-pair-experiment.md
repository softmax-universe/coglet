# Input-node localization and bounded exact-pair experiment

Not a route fix, acoustic acceptance, or merge clearance. Both complete seed-203
failures and the frozen thresholds remain unchanged.

## Signed localization result

At source `3805e4a363be786581f2b25c8b74433f907271db`, owner-signed
`route-stage-signed-3805e4a3/FaceAcoustic.app` passed the original leaf+identifier
strict codesign requirement. All 37 file-backed Mach-O sections match the pinned
raw release binary (receipt in `run3cfe8ab9/`). Fresh app-launched read-only
microphone status was 3 (authorized). The inventory contains the expected USB
input-only mic and LG output-only speakers.

Exactly two soundless reused-host cycles completed with tracing enabled through
per-launch `open --env FACE_AUDIO_ROUTE_TRACE=1`. In BOTH cycles:

- after output selection, AU CurrentDevice was LG (79);
- immediately after materializing inputNode, input AND output AU CurrentDevice
  were 147 (the default aggregate), and stayed there through start;
- the independent exact-PID observer recorded 30 active-output samples, ALL with
  physical input USB 94 and physical output Mac mini Speakers 73, never LG 79.

36 observer samples total; each cycle retained 38,400 measured capture frames,
zero starved cycles, zero setter recoveries. Frame progress is not callback or
hardware timing. AU readbacks alone are not physical-route proof; the independent
process-route evidence is essential. Numeric device IDs are session-local.
This isolates reversion to input-node materialization on the nil-input/explicit-
output, AEC-off path; it does not explain every earlier acoustic failure or prove
AEC routing. No playback, volume write, default-device write, consent request,
service change or room PCM persistence occurred. Volume was 35 before and after.

## Next bounded experiment (not yet hardware-verified)

`FACE_AUDIO_DIAGNOSTIC_EXACT_PAIR=1` is an opt-in experiment restricted to
`--diagnose-reused-host-lifecycle`, default-input selection, explicit output and
AEC off. Without the flag, the production route-selection sequence is unchanged.
Other modes/AEC/explicit-input combinations fail closed rather than silently
falling back. Do not set global launch environment variables.

The experiment resolves the current default input and requested output, requires
DISTINCT input-only and output-only endpoints (the present rig), and creates a
unique private, non-stacked aggregate with exactly those two UIDs. The output is
the main clock, input has drift compensation. It verifies full ordered UID
membership plus exact active sub-device UIDs. Active IDs identify AudioSubDevice
objects, not the physical AudioDevices; their inherited device UID is read before
comparison. No system default is mutated.

Both engine I/O nodes and VP-off state are materialized before binding their
CurrentDevice to that aggregate, before input format, connections, taps or prepare.
Membership and AU readbacks are checked after binding, before prepare and after
start. Errors propagate to normal graph-stop cleanup; no retry/default fallback
or accepted setter error is used on the experimental path. The graph releases
its engine before releasing/destroying the owned aggregate, including partial
start failure. Destroy errors are emitted to stderr, not hidden as success.

This is deliberately NOT a general product aggregate implementation: mixed-
direction/duplex endpoints and AEC are rejected. A successful soundless experiment
would not establish production AEC parity, acoustic latency, calibrated levels,
word-exact accuracy or seed-203 acceptance. Do not promote it automatically.

Named tests in `DiagnosticDuplexRouteTests` cover opt-in restrictions, private
composition/directions/clock policy, invalid endpoint pairs, full+active membership,
create-error cleanup, validation-error cleanup, successful-owner cleanup and
unknown-ID handling. These injected tests do not exercise real HAL routing.

After real native tests/build, a NEW hash-pinned owner-terminal original-signer
bundle is required. Existing valid bundles must not be overwritten or re-signed.
Then verify strict original identity and raw/signed sections; read-only app mic
status; run ONLY two soundless cycles with both per-launch environment flags and
the exact-PID physical observer. Preserve partial failures, device inventory,
aggregate disappearance after exit and unchanged system defaults. No acoustic
runner, calibration, playback or volume changes in this experiment. Running
physical LG output and validated USB input must be established before any later
acoustic work. Even that leaves production routing/AEC and prior frozen gate
failures to resolve before final review, green CI and merge queue.

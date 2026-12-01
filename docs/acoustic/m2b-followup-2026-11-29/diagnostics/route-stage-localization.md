# Next bounded discriminator: graph-stage route readbacks

This is instrumentation, **not a routing fix, acoustic PASS, or merge clearance**.
The two complete seed-203 failures and frozen thresholds remain unchanged.

## Why another binary

The running-route evidence in `run89f04e07/` establishes actual duplex output on
Mac mini Speakers rather than the requested LG. It does not identify the source
operation that reinstalls AVAudioEngine's cached default aggregate. Moving the
setter without measuring its effect, or introducing a process-private aggregate
without lifecycle/direction/AEC validation, would guess at that missing step.

Source `3805e4a3` adds opt-in `FACE_AUDIO_ROUTE_TRACE=1` startup diagnostics.
It emits JSON lines to stderr after input selection, output selection, input-node
materialization, voice-processing setup, input-format access, source connection,
AEC output connection (when enabled), input tap installation, prepare, and start.
A thrown start emits `start-threw` before propagating the same error.

Each record has kind `face-audio-route-stage`, stage, wall-clock seconds,
engine-running flag, and optional input/output AU `CurrentDevice` readbacks.
Readbacks retain getter status and byte count; failed/malformed/unknown values
never become a purported device. Missing units are omitted. This is **AU state**,
not physical I/O or callback telemetry, and must be paired with the external
process-device observer. Getter timing can perturb a startup race; do not infer
that enabling tracing fixes behavior.

The suppliers are lazy: with tracing disabled no new node/unit getter runs.
Even with tracing enabled, a nil-input selection does not instantiate inputNode
early; nil-output paths do not instantiate outputNode just to trace it. The
existing explicit-output path already materialized outputNode before subsequent
stage reads. No setter, retry, aggregate creation, volume/default mutation, new
permission request, callback logging, or room-PCM persistence was added.

## Named native tests

`RouteStageTraceTests`:

- `validReadPreservesDeviceStatusAndSize`
- `failedMalformedAndUnknownReadsDoNotInventADevice`
- `disabledTraceDoesNotAccessUnitSuppliers`
- `eventJSONDistinguishesAbsentUnitAndFailedRead`

These test injected read/serialization behavior, not CoreAudio routing.
Run them via the mini's normal shared Swift shim/lock, alongside
`CaptureProgressTests` and existing device-selection tests, then build release
`face-acoustic`. A zero-test target section is not a test pass.

## Hardware protocol after native build and fresh owner signing

1. Pin clean source and raw release hash in a NEW signing recipe and destination.
   Keep the already-valid signed f3d6876 bundle untouched. Original-identity
   signing remains owner-terminal-only; never credentials in chat, ad-hoc identity,
   ACL/TCC changes, global launch environment changes or system-default changes.
2. Verify the new bundle's strict original leaf+identifier requirement and its
   source/build correspondence. Use fresh app-launched read-only permission status.
3. Run only two soundless `--diagnose-reused-host-lifecycle` cycles, with the
   existing validated default USB input UID and explicit LG output UID, fresh
   output directory, stdout/stderr redirected, and exact-PID external observer.
   The installed mini's `open` usage was read and supports per-launch
   `--env FACE_AUDIO_ROUTE_TRACE=1`; shell environment alone is not an app-launch
   environment receipt. Do not set `launchctl` environment.
4. Preserve all stages, partial failures and observer errors. Resolve physical
   names/UIDs from the current device inventory; numerical IDs are session-local.
   Compare the first output-device change after selection against native route
   events and actual running devices. Do not treat AU readback alone as clearance.
5. Choose and test the smallest explicit-pair binding fix from that observation.
   A private aggregate is still only a candidate: it needs exact physical input
   and output membership, owned lifetime/partial-start cleanup and AEC parity.
   No global-default workaround is acceptable. The route must be verified while
   running before playback/calibration. Remaining capture/calibration and word
   discrepancies must still be grounded before one fresh guarded seed-203 run.

Only an actual frozen held-out PASS, independent exact-head review and green
required CI can permit ready/merge queue. Read back terminal MERGED before calling
PR #228 landed. The diagnostics in this document satisfy none of those gates.

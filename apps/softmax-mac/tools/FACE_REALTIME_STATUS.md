# Face realtime session and work routing status

The installer now builds `coglets/face` by default (the explicit trap-injection
fixture still builds speech-echo). Local mode retains terminal-transcript echo.
Opt into a provider preset with `--realtime-route openai_realtime` or
`--realtime-route gemini_live`; the app preference and hub authorization must
match. The installer refuses replacement of an existing runtime/WAL. Set
`CARGO_TARGET_DIR` to an owner-private directory for concurrent verification.

A configured Face proposes `speech.session_open` on capture start. Only its
SDK-admitted native action enables captured audio submission; provider readiness
alone does not. An admitted successful open suppresses the duplicate local echo.
A failed open retains local behavior. Session admission has a bounded timeout and
not-yet-submitted audio may take the existing explicit local fallback.

Provider calls are mapped once into dotted `face.do`, `face.ask`, or
`face.remember` speech.work requests, not also executable speech.tool_call events.
The Swift SDK stages a whole batch before event publication, enforces four pending
calls, 128 remembered calls per epoch, deterministic-CBOR byte budgets and exact
owner/turn/call/epoch result admission. Work epoch is persisted independently of
grant epoch and advances on restart/fencing. SDK native completion emits
work_done before the action outcome. The bridge supplies the verified completion
as that provider call's function result, not an unrelated injected message or a
second result after a started acknowledgment.

## Live capture, timing and interruption (S1)

- PushToTalk forwards the existing `AudioCapture.frames` (FaceAudioKit; no second
  engine) to `RealtimeVoiceSession.liveFrame` only while the key is held. Frames
  upload before release only when the provider is ready and the SDK admitted the
  session; earlier frames wait in a bounded (120 s) buffer. Release uploads only
  the authoritative drain's remainder after a contiguous sample cursor, then sends
  exactly one commit. A gap/rate change stops live upload; a misaligned origin
  fails closed to the local fallback and never commits.
- `TurnTimingRecorder` is wired to real events (key_down, capture_start,
  first_upload, key_up, first_audio, playback_end, barge_in) and published as a
  redacted line (`ShellModel.voiceTimingDiagnostics`).
- Portable tests cover live-before-release, admission gating, no duplicate bytes
  (both routes), gap fill, timing, and interruption order (renderer stop/sample,
  `response.cancel`, then `conversation.item.truncate` at rendered ms, drained
  close, late-provider fence, then start/barge_in/position on the next press).
- Limits: bytes already sent live cannot be recalled, so audio between the
  capture poll and key-up (about one 20 ms poll) may exceed the trimmed
  utterance. Not tested on macOS hardware, real providers or the full app target.

## Remaining blockers: not end-to-end completion proof

- The proposed `intent.request` / `intent.report` application work route has no
  installed spec binding or authorized consumer. Face therefore returns terminal
  `unavailable` for all well-formed `do`/`ask`/`remember` requests; malformed calls
  return `invalid_argument`. The former speculative intent dispatch and report
  subscription have been removed. No `started` function acknowledgment, injected
  message, real work execution or memory write is claimed. ADR-0051 and its
  separately qualified catalog/consumer path remain prerequisites for enabling
  tools. See `FACE_WORK_AUTHORIZATION.md` and `coglets/face/README.md`.
- Native macOS RuntimeHost/app compilation, real provider calls, acoustics,
  capture streaming and full interruption/cancellation ordering still require
  integration verification. These changes are not speech-profile conformance.
- Generic SDK start/barge cancellation and native close notifications are fenced,
  but the precise start/barge_in/position/work_done ordering needs a native
  integration test before claiming ADR-0010 interruption conformance.

## Verification performed

- Face Rust suite: 16 controller + 6 tool tests passed, including admitted-cloud
  echo suppression, failed-open local fallback and stale/foreign completion fences.
- Swift SDK `--filter CogletSurfaceTests`: 73 tests passed, including new staged
  work, admitted completion/retry and restart-fencing tests.
- App Surface package: 97 tests passed on Linux.
- Real Voice production sources were symlinked into a private portable Swift
  harness: 17 provider/session tests passed. One unrelated ProcessHubLink pipe
  test was excluded because the full app target imports macOS Security. A
  scheduling-only fixture failure was fixed by waiting for the socket callback,
  not a fixed number of yields.
- Real wasm32-wasip1 Face build and installer/R3 qualification completed. The
  private installed config's identity, preset, work operations, Wasm bytes and
  empty initial effects were read back and checked.
- Speech handoff spec tests: 7 passed.
- Full app package is not portable (`Security` is unavailable on Linux). Full SDK
  discovery timed out in existing CodecTests.testRecursiveFixtures; the 73-test
  adapter suite above completed independently.

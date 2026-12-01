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

## Remaining blockers: not end-to-end completion proof

- Face's pre-existing `intent.request` / `intent.report` application work route
  has no binding in `spec/`, and the installed RuntimeHost has no implementation
  connecting that proposed action to an authorized router executor and returning
  reports. ADR-0010 defines the speech handoff but does not define this application
  protocol. Do not advertise successful background execution or invent an
  adapter-to-agent bypass. Resolve the ordinary authorized work route (and any
  required ADR) before enabling real background tools.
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

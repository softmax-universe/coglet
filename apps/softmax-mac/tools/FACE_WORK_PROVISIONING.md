# Face work provisioning and Realtime return boundary

This slice is **not end-to-end work execution**. The Mac app supervisor currently
starts one authenticated surface-service binding. Although the daemon now accepts
explicit `--additional-surface-binding SOCKET BINDING_JSON UID` listeners sharing
one WAL (up to eight distinct sources), that mechanism installs no WorkRouter or
executor. A configured Face mapping requires a
*different* authenticated router report source. `RuntimeHost` therefore validates
an explicit mapping and refuses activation before spawning the helper. It never
publishes a report using the speech surface identity or borrows an administrator's
memory-write authority. Existing unconfigured Face behavior remains fail-closed.

## Explicit provisioning

`tools/install_speech_echo.py` accepts these optional arguments together:

- `--realtime-route openai_realtime` (or `gemini_live`)
- `--work-config <operator-owned JSON file>`
- `--coglet-id <exact installed Face coglet identity>`
- `--surface-id <exact authenticated speech surface identity>`
- three separate `--work-grant` arguments: `intent.request`, `intent.cancel`,
  `intent.report`

The JSON has exactly `catalog_sha256`, `speech_source`, `router_source`, `executor`,
`timeout_us`. The installer reads and verifies the exact release catalog bytes and
`spec/catalogs/intent.catalog.v1.sha256`; it does not invent source or executor
identities. Sources must be distinct; the executor must be a distinct exact coglet.
The timeout is an integer in `1...30000000` microseconds. Unknown fields, duplicate
keys, absent grants, wrong pins and malformed identities fail before compilation
or output creation. The original JSON bytes become `/code/face/work.json`.

This prepares a mapping and explicit Face manifest selections, **not** an installed
router/executor or a grant to write/query memory. The single-binding host will
refuse this configuration with a concrete missing-service error. Do not deploy it
as a functional work preset until the independent service lifecycle exists.

Swift `FaceWorkProvisioning` checks the same release pin, closed fields, source
separation, timeout, distinct exact manifest owner/executor and explicit manifest
selections. Hand-edited runtime configurations cannot bypass the installer's
actor-separation check. `AppSurfaceProvisioning`
accepts only the Face-side intent subset: request, cancel, report. It never selects
executor-side `intent.assign`/`intent.complete`, `memory.write`, a memory query, or
screen/overlay resources just because an intent catalog was installed.

## Realtime return path implemented here

- The runtime tags SDK-admitted `speech.work_result` actions with the provider
  incarnation resolved from the exact staged `(turn, epoch)` binding. Missing or
  ambiguous bindings are unroutable. The app checks that incarnation before
  forwarding the result, so a reused call ID on a successor socket is insufficient.
- The frozen speech result contract admits `succeeded` and `failed`, each
  completing the original provider function at most once. Face maps intent
  `cancelled`/`needs_help` reports to `failed` with the corresponding error; the
  bridge does not invent new speech statuses. `working`/`started` are not terminal completion.
  No unrelated system-message injection claims work finished.
- An observation rejected after an async handoff cannot send its failure into a
  replacement provider session. Playback position and barge-in observations
  accepted by the SDK feed the existing local overlay pacer. This only paces
  already-present marks; it grants no overlay operation and captures no screen.
- The shared provider descriptions now say tools wait for verified completion.
  `ask` can request recall only through a separately installed scoped query route.
  No new `recall` tool is advertised: the frozen speech-work schema defines only
  `face.do`, `face.ask`, `face.remember`.

## Missing runtime seams / required follow-up APIs

1. A helper/runtime supervisor must host separately authenticated speech and
   router surface services, retaining distinct identity ledgers and native tokens.
   A second label on the current speech session is not a second source.
2. An installed WorkRouter backend must admit/cancel work with durable exact
   owner/executor/request/turn/call/epoch/deadline provenance, dispatch to the real
   executor under that executor's grants, and publish retained authenticated
   reports from the configured router source. `RuntimeSurfaceBackend` currently
   accepts only speech/Face and `softmax.app.*`; there is no such backend here.
3. Real `ask`/recall and `remember` require executor-side scoped memory query and
   exact actor-authorized peered memory-write APIs. Neither a provider call nor
   `--work-grant intent.request` grants memory access or disclosure permission.
4. Screen perception and overlay actions require installed SDK native backends
   and read/outcome/event return paths. `ScreenCaptureAdapter` and `OverlayAdapter`
   are native components, not currently installed RuntimeSurfaceBackend routes.
   Realtime transports expose function results/text/audio, no authorized private
   frame-handle attachment API. Do not serialize raw image bytes into CBOR or
   capture/upload a frame merely on a provider's request.
5. After those seams exist, replace the explicit startup refusal with validated
   service installation, then prove guest -> actual router -> actual executor ->
   retained report -> exact provider function on macOS, including revocation,
   barge-in, restart and timeout. Mock transport tests are not that proof.

## Tests

Portable installer/security tests:

```
python3 -m unittest discover -s apps/softmax-mac/scripts/tests -p test_face_work_provisioning.py -v
```

Native macOS CI suites (not executable on a Linux worker without Swift/macOS):

```
swift test --package-path apps/softmax-mac/Surface --filter FaceWorkProvisioningTests
swift test --package-path apps/softmax-mac/Runtime --filter RuntimeSpeechWorkBindingTests
swift test --package-path apps/softmax-mac --filter FaceWorkTerminalTests
```

The native tests cover explicit configuration/grants, pin drift, malformed source
identity/timeout, no executor or memory grant expansion, exact/ambiguous provider
binding, and one terminal function result for each status without injection.

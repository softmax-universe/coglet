# Compact browser bears

The appearance menu on `<coglet-babybear>` selects BearKit IDs 1–10 and one of
eight independent palettes. Both persist in origin-local `babybear-appearance-v1`
as `{ "bear": 1, "scheme": "original" }`. Invalid data falls back independently;
blocked storage leaves the picker usable for this page. The element draws the chosen
BearKit 3D bear, including Biscuit (ID 1) for an unset or `classic` account choice.
Compact Canvas 2D drawings retain the legacy expression timings as a loading,
failed-load, unavailable-WebGL2 or lost-context fallback. Saved choices are not migrated.

`catalog.js` is generated from the public BearKit assets by
`python3 surfaces/browser-runtime/dev/compact-bears.py`; `--check` checks drift.
It contains ten stable numeric IDs, role palettes, all 97 behavior names projected
onto existing face channels, and long-wait/long-work sequences. Props are compact
existing face effects, not full native props. Existing expressions win for names
already supported. `CompactPlayer` can be reused by another browser adapter;
`selection.js` has no service dependency. Adapters may share these IDs, scheme
names and the versioned storage shape without needing simultaneous changes.
Storage remains per origin, not account-wide or automatically extension-synced.

Thinking changes ideas after ten seconds but never pretends to type/work.
Only explicit `working`, `long-work`, `typing` or `coding` signals request work.
Listening and speech override beats and waits. Unknown names return to idle.
Switching appearance preserves the conversation/player. Hidden documents stop
rendering and resume on visibility; disconnected elements cancel frame timers.
Drawing is bounded to 24 Hz (2 Hz for reduced motion), 360 px and DPR 2.

Verification:

- `node --test surfaces/browser-runtime/dev/bears.test.mjs surfaces/browser-runtime/dev/face.test.mjs`
- `NODE_PATH=<playwright-install>/node_modules node surfaces/browser-runtime/dev/bears-browser.test.mjs`
- `NODE_PATH=<playwright-install>/node_modules node surfaces/browser-runtime/dev/away.test.mjs`

The browser fixture checks all 80 choices, persistence, distinct rendered images,
CPU task duration, hidden pause and reduced motion with headless Chromium.
These fixture measurements do not qualify every physical device or native GPU.

## 3D bears

`bear-stage.js` draws BearKit's ten models with WebGL2, without a 3D library.
Customize and every `<coglet-babybear>` use it. The element requests assets only
while its face owns the turn, is revealed, intersects the viewport and the document
is visible; no gallery is requested. `looks.js` still applies account choices on
pages that load `/v1/connect/appearance`, without writing local or account choices.

`FaceStage(canvas, ready)` in `face-stage.js` is the reusable rendering-only module
for browser adapters. Call `select(choice)`; then `draw(seconds, reduceMotion, compactPose,
{name, gaze: [x,y], level})` while visible, `pause()` while hidden, and `dispose()` on
removal. `level` is optional voice loudness in 0…1, or null for authored speech;
`compactPose.zip` closes and zips the mouth independently of mood. It imports no
service, microphone or conversation code. The element's CompactPlayer continues
to own beats, listening/speech priority and long-wait/work timing. No extension
repository or deployed service needs to change for this web change to work.

Run `NODE_PATH=<playwright-install>/node_modules node surfaces/browser-runtime/dev/face-3d-browser.test.mjs`
for element-level 3D, choice, visibility, fallback and signal qualification.

- `Stage3D(canvas, ready)`, which loads nothing before its first `draw`: `select({bear: 1..10, scheme})`, `show(behavior)`,
  `draw(clockSeconds, still, level)`, `dispose()`. The canvas is an ordinary 2D one; the compact
  bear is drawn on it while a model loads and when WebGL2, loading or the context fails.
  `still` is the pose for Reduce Motion. Nothing is drawn while the document is hidden.
- `pictures(scheme, size, (id, canvas) => ...)`: ten still pictures from one short-lived context.
  It fetches every model.
- `build.sh` wraps `apps/softmax-mac/BearKit/Assets` as modules (`dev/bear-models.mjs`); they
  are fetched one bear at a time. The page service sends them uncompressed unless a proxy compresses.
- `bear-file.js`, `bear-player.js`, `bear-rig.js`, `bear-palette.js`, `bear-renderer.js` and the
  shaders port BearKit. After changing BearKit's player, rig or behaviors, port the change, run
  `dev/bears-swift/make.sh` (swiftc, Linux is enough) and `node --test dev/bears-3d.test.mjs`.
  `dev/bears-3d-browser.test.mjs` draws them in Chromium.

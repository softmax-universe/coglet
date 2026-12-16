# BabybearFace

Native Canvas/Metal Babybear renderer ported from softmax-universe/babybear
commit 0094eea9712134bb6941ad50a1f8e17c3d0fd421:
client/swift-client/Sources/BBClientCore/Face and lib/bear-face/expressions.json.
The source shader is retained for reference; BearClaySource compiles it at runtime.

This is a rendering-only Swift 5 module (matching the upstream module's language
mode), consumed by the Swift 6 Softmax app. It imports no Babybear service, hub,
voice transport or action-admission implementation. BearSceneModel is intentionally
not copied: its Babybear RPC poller is not a Softmax runtime source of truth.
Scene value/drawing types are retained as dependencies of the renderer.

Local adaptations: package-owned expressions resource; floating colors inlined
instead of importing Babybear voice UI; no VoiceRingMode extension. Softmax maps
its existing FaceDriver state into the renderer at the product boundary.

The requested complete native port exceeds the repository's 1,500 changed-line
slice guideline. This cohesive port is the documented size exception: splitting
up the mutually dependent drawing files would ship inert prefixes rather than a
working renderer. Individual production files remain below 1,000 physical lines.

Run on macOS: swift test --package-path apps/softmax-mac --filter BabybearFaceTests

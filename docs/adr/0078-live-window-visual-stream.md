# ADR-0078: Opt-in single-window live visual stream for visual proactivity

- Status: Proposed
- Date: 2026-12-29
- Supersedes / superseded by: Amends ADR-0049 (companion adapters) and `spec/capabilities/screen-overlay.md` (§1)

## Context

`spec/capabilities/screen-overlay.md` (§1, backed by ADR-0049) currently mandates strict on-demand single-frame capture (`screen.capture` or push-to-talk key-down) and forbids continuous video streaming, while `ScreenCaptureAdapter.swift` caps capture at 4 frames per 10,000 ms (0.4 fps). Meanwhile, `GeminiLiveTransport.swift` already implements `screenFramesGranted` and `sendScreenFrame(jpeg:)`.

On-demand single-frame capture is the right privacy default, but it precludes real-time visual proactivity—such as a cogent watching the user work in Blender, an editor, or a game and proactively interjecting when a mistake occurs without waiting for an audio cue (as demonstrated by Thinking Machines Lab's Interaction Models visual proactivity benchmarks).

## Decision

Introduce a strictly opt-in **Live Window Visual Stream** mode as an amendment to ADR-0049, while preserving single-frame on-demand capture as the default:

1. **Separate explicit opt-in:** Disabled by default. Enabled only via a dedicated user toggle in `ScreenAwarenessSettings.swift` ("Share live window with voice session") distinct from on-demand capture and macOS Screen Recording TCC. No coglet action or provider tool call may enable it.
2. **Single-window scope & self-window exclusion:** Scoped to one explicitly selected window or app (never ambient full-desktop recording by default), continuing to enforce `SoftmaxWindowExclusion.swift` (`SCContentFilter` excluding all Softmax UI/overlays).
3. **Persistent indicator & instant kill switch:** Whenever live streaming is active, the menu bar and orb display a persistent **Live Screen** badge with a 1-click instant kill switch that stops `SCStream` capture, cancels provider uploads, and emits the existing `screen.revoked` event.
4. **Zero raw pixels on the CBOR wire or in Wasm:** Frames flow strictly native-to-native from `ScreenCaptureAdapter` (hash-deduplicated via `FrameSettleSampler`, initially capped at 1–2 fps) directly into the existing `GeminiLiveTransport.sendScreenFrame(jpeg:)` (or future full-duplex provider transport). Stream start/stop remains adapter-local initially (emitting only existing `screen.revoked` on stop/revoke so SHA-256-pinned `spec/catalogs/screen.catalog.v1.json` stays untouched).
5. **Race-free per-frame privacy & revocation gate:** Every `SCStream` frame callback must synchronously re-check `privateWindowPolicy.isPrivate(...)` (blocking Incognito tabs or private sheets opened mid-stream) and an atomic `revocationGeneration` counter immediately before calling `sendScreenFrame(jpeg:)`.
6. **Hard idle timeout:** Auto-stops after a bounded idle interval with no audio or window activity.

## Alternatives

- **Keeping strict on-demand capture only:** Preserves maximum simplicity but makes visual proactivity impossible.
- **Sending continuous frames through Wasm or CBOR:** Violates Coglet's deterministic step/replay model and binary-free CBOR contract.

## Consequences

- No implementation may land until this ADR is accepted.
- Once accepted, implementation rides existing `ScreenCaptureAdapter`, `FrameSettleSampler`, `SoftmaxWindowExclusion`, and `GeminiLiveTransport.sendScreenFrame(jpeg:)` without adding a parallel transport or mutating `screen.catalog.v1.json`.

---
status: idea
priority: medium
source: https://thinkingmachines.ai/blog/interaction-models/
created: 2026-12-29
---

# Opt-In Window-Scoped Live Visual Stream for Visual Proactivity

- **Proposed ADR:** [ADR-0078](../adr/0078-live-window-visual-stream.md) (amends ADR-0049 and `spec/capabilities/screen-overlay.md` §1)
- **Inspiration:** Thinking Machines Lab, *Interaction Models: A Scalable Approach to Human-AI Collaboration* (May 2026) — visual proactivity (`RepCount-A`, `ProactiveVideoQA`, `Charades`)

## Problem / Motivation

`spec/capabilities/screen-overlay.md` (§1) enforces strict single-frame on-demand capture, and `apps/softmax-mac/Sources/SoftmaxApp/Screen/ScreenCaptureAdapter.swift` caps capture at 4 frames per 10 s (0.4 fps). That is the right privacy default, but it prevents a live voice session from noticing visual changes in Blender, an editor, or a game and proactively interjecting without an audio cue.

`GeminiLiveTransport.swift` already ships `screenFramesGranted` and `sendScreenFrame(jpeg: Data)` (`["realtimeInput": ["video": ...]]`), so the transport sink already exists.

## Proposed Design

1. **Require ADR-0078 acceptance before implementation** (explicitly amending ADR-0049's no-continuous-streaming boundary).
2. **Single-window `SCStream` feeder in `ScreenCaptureAdapter.swift`:**
   - Gated by a separate local-only toggle in `ScreenAwarenessSettings.swift` ("Share live window with voice session"), off by default.
   - Scoped to one user-selected window/app; continues enforcing `SoftmaxWindowExclusion.swift` (`SCContentFilter`).
   - Hash-deduplicated via `FrameSettleSampler` and initially capped at 1–2 fps so static screens transmit zero frames.
   - **Per-frame privacy & revocation gate:** synchronously re-check `privateWindowPolicy.isPrivate(...)` and an atomic `revocationGeneration` counter on every frame callback immediately before `GeminiLiveTransport.sendScreenFrame(jpeg:)`.
3. **UX & Kill Switch:**
   - Persistent menu-bar + orb **Live Screen** badge with 1-click stop (cancels `SCStream`, bumps `revocationGeneration`, emits existing `screen.revoked`).
   - Auto-stops after bounded idle timeout with no audio or window activity.
4. **Zero CBOR / Wasm impact:**
   - Raw frames stay strictly native-to-native; `spec/catalogs/screen.catalog.v1.json` stays untouched unless guest-visible stream lifecycle events are later needed.

## Non-goals

- Full-desktop ambient recording by default.
- Sending raw video frames over CBOR or stepping Wasm coglets at video frame rate.

## Acceptance Criteria

- [ ] ADR-0078 accepted.
- [ ] Unit tests cover mid-stream `private_window` suppression (e.g., Incognito/private sheet opened in shared window) and instant `revocationGeneration` fencing before `sendScreenFrame(jpeg:)`.
- [ ] Hash deduplication skips unchanged frames and idle timeout cleanly stops `SCStream` and emits `screen.revoked`.

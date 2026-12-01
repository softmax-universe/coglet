# Softmax for Mac — companion architecture and vertical-slice plan

Companion implementation architecture for
[ADR-0049](../adr/0049-softmax-mac-companion-adapters.md),
[screen and overlay capabilities](../../spec/capabilities/screen-overlay.md), and
[browser, MCP, and macOS capabilities](../../spec/capabilities/browser-mcp-macos.md).
Read alongside [Softmax for Mac visual design](softmax-app.md),
[Softmax Mac implementation plan](softmax-app-implementation.md), and
[The Softmax app](../cogent-design/softmax-app.md).

This document defines the concrete macOS process topology, module layout,
entitlements, budgets, and five vertical slices (`S1`–`S5`) to take
`apps/softmax-mac/` from the single-coglet `speech-echo` skeleton to a daily-use
companion without weakening Coglet's Wasm sandbox, capability grants, secret
isolation, or deterministic replay.

---

## 1. Process topology and helper-process isolation

`apps/softmax-mac/README.md` currently notes a critical fault boundary:
executing WAMR in-process inside `Softmax.app` means any C-level fault, OOM, or
`SIGSEGV` terminates the entire Mac UI. We resolve that by moving all heavy
runtime and external-bridge execution into bundled helper processes under
`Softmax.app/Contents/Helpers/`, matching the existing `HubTransport` pattern:

```text
Softmax.app/Contents/
├── MacOS/
│   └── Softmax                        # Native Swift 6 / AppKit / SwiftUI / Metal UI + OS adapters
│                                      # - MenuBar, Face, Orb, TalkHUD, Settings, Onboarding
│                                      # - AudioCapture / RealtimeVoiceClient (OpenAI + Gemini Live)
│                                      # - ScreenCaptureAdapter (ScreenCaptureKit + SettleSampler + PDFKit)
│                                      # - OverlayEngine (JSC -> Core Animation 2D, JSC -> Metal 3D)
│                                      # - MacOSAutomationAdapter (AppleScript/Shortcuts + macos.step)
│                                      # - SoftmaxAppAdapter (ADR-0030 semantic control tree)
├── Helpers/
│   ├── cogletd                        # Rust/WAMR coglet runtime + local router/hub (0600 Unix socket)
│   ├── HubTransport                   # Existing iroh QUIC peer transport helper
│   ├── SoftmaxBrowserHost             # Chrome Native Messaging host <-> 127.0.0.1 loopback bridge
│   └── SoftmaxMCPHost                 # Composio MCP client + local stdio-to-HTTP MCP supervisor
├── Frameworks/
│   └── Sparkle.framework              # EdDSA-signed auto-updates (deferred during active audio)
└── Resources/
    ├── Assets.xcassets
    ├── Overlay/                       # Pinned zero-network 2D drawing engine + 3D geometry kernel JS
    ├── AudioCues/                     # Optional subtle async cues (launch, done, needs-you, draw foley)
    └── Catalogs/                      # Digest-pinned ADR-0022 product extension catalogs + schemas
```

### Crash & lifecycle invariants

- **Supervisor ownership:** `Softmax.app` launches helpers with clean
  environments (no inherited ambient API keys), pins each child to a private
  `0700` runtime directory under `~/Library/Application Support/Softmax/`, and
  connects over `0600` Unix sockets or per-session bearer-authenticated
  `127.0.0.1` loopback ports.
- **Fault containment:** If `cogletd`, `SoftmaxBrowserHost`, or
  `SoftmaxMCPHost` crashes or is `SIGKILL`ed:
  1. `Softmax.app` stays alive and immediately cancels active playback, stops
     microphone capture, clears live overlays, and aborts any in-flight
     `macos.step`.
  2. The menu bar and Face display an honest degraded/error state with a
     one-click **Restart runtime** or **Reconnect bridge** recovery action.
  3. No silent state fabrication or automatic unconfirmed replay of failed
     external writes occurs.
- **Clean shutdown:** On `⌘Q` or menu **Quit**, `Softmax.app` stops capture and
  playback, dismisses overlays, closes browser task tabs not marked `keep`,
  terminates child MCP servers, and cleanly shuts down `cogletd` before exit.

---

## 2. Subsystem blueprints

### 2.1 Dual-provider Realtime Voice (`speech.session`)

Target modules under `apps/softmax-mac/Sources/SoftmaxApp/Voice/`:

| File | Responsibility |
|---|---|
| `RealtimeSessionManager.swift` | Owns the active `speech.session` lifecycle, short-lived ephemeral token fetch from the hub/auth endpoint, and route selection (`openai_realtime` vs `gemini_live` vs `local_mac`). |
| `OpenAIRealtimeTransport.swift` | Direct WebSocket client to `wss://api.openai.com/v1/realtime`, streaming mono 24 kHz PCM16 from `FaceAudioKit`, sending explicit turn-commit on PTT release, handling server tool calls, and sending `conversation.item.truncate` at exact `played_ms` on barge-in. |
| `GeminiLiveTransport.swift` | Direct WebSocket client to `BidiGenerateContentConstrained`, supporting bidirectional audio plus optional on-demand `screen.capture` JPEG frames on the same session when `screen.perception` is granted. |
| `WarmEarsController.swift` | Keeps the selected realtime transport pre-warmed while the user is active (bounded idle TTL, default `120 s`), tearing it down cleanly on idle expiry, sleep, or network drop. **Never opens the microphone during pre-warm.** |
| `TurnTimingRecorder.swift` | Captures monotonic timestamps (`key_down`, `capture_start`, `key_up`, `first_audio`, `playback_end`, `barge_in`) into redacted local diagnostics (`OneBrain`-style timing HUD behind Advanced settings). |

Key integration rules:
- Reuses `surfaces/face-mac/` (`FaceAudioKit`, `VoiceProcessingIO`/AEC,
  `FacePlaybackSession`, `RuntimeSpeechPlayback`) — no duplicate `AVAudioEngine`.
- Every provider event normalizes into the exact `speech.start`,
  `speech.partial`, `speech.end`, `speech.position`, `speech.barge_in`, and
  `speech.tool_call` envelopes of [spec/capabilities/speech.md](../../spec/capabilities/speech.md).
- When offline or when token minting fails, degrades transparently to local
  on-Mac speech (or text input in the conversation panel) and shows the actual
  active mode in the menu bar and Audio settings.

### 2.2 On-demand Screen & Document Perception (`screen.perception`)

Target modules under `apps/softmax-mac/Sources/SoftmaxApp/Screen/`:

| File | Responsibility |
|---|---|
| `ScreenCaptureAdapter.swift` | Implements `screen.active_window` and `screen.capture` using `ScreenCaptureKit`. Requests Screen Recording TCC only when the user enables screen context. |
| `SoftmaxWindowExclusion.swift` | Maintains the live set of all `NSWindow`/`NSPanel` window numbers owned by `Softmax.app` and builds `SCContentFilter` excluding them from every capture. |
| `FrameSettleSampler.swift` | Bounded `0..250 ms` frame-stability sampler that avoids capturing mid-scroll or mid-transition frames. |
| `PrivateFrameStore.swift` | Owner-scoped ephemeral blob cache (memory-first with `0600` spill, 300 s TTL, max 16 live frames), minting 32-hex `frame_id` + SHA-256 handles for CBOR envelopes and purging immediately on revocation or quit. |
| `ActiveDocumentReader.swift` | Implements `screen.document`: reads `AXDocument` from the frontmost window and extracts bounded text (`PDFKit` for PDFs, UTF-8 text/markdown/CSV parsers), respecting per-folder macOS TCC and hard `65,536`-byte / `32`-page limits. |

### 2.3 Zero-WebView Native Overlay (`display.overlay`)

Target modules under `apps/softmax-mac/Sources/SoftmaxApp/Overlay/`:

| File | Responsibility |
|---|---|
| `OverlayWindowManager.swift` | Manages one transparent, non-activating `.screenSaver`-level `NSPanel` (`.canJoinAllSpaces`) per display, registered with `SoftmaxWindowExclusion`. |
| `OverlayPointerStage.swift` | Renders smooth companion cursor flight and region highlights (`circle`, `underline`, `box`, `arrow`) in Core Animation; collapses to instant placement under Reduce Motion. |
| `OverlaySketchRuntime.swift` | Hosts a zero-network, zero-FS **JavaScriptCore (`JSC`)** VM running the pinned 2D drawing engine (`Resources/Overlay/draw-engine.js` + `draw-native.js`), measuring text with **Core Text**, enforcing a 50 ms step / 16 MB heap ceiling, and draining render records to native `CALayer` strokes. |
| `OverlayThreeKernel.swift` | Dedicated background **JSC** queue running the tree-shaken Three.js geometry builder (`Resources/Overlay/three-core.js` + `three-parts.js`), enforcing `MAX_VERTICES = 120,000` per part and `32` parts per scene. |
| `OverlayMetalStageView.swift` | Native `MTKView` / `CAMetalLayer` renderer displaying typed mesh buffers from `OverlayThreeKernel` inside a draggable, orbitable floating card. |
| `OverlayScrollFollower.swift` | Optional `AXUIElement` scroll watcher translating window-anchored highlights/sketches by live scroll deltas and hiding them if the target window closes. |
| `OverlaySpeechPacer.swift` | Subscribes to native `speech.position` and `speech.barge_in` to pace stroke reveals against speech beats and pause cleanly on interruption. |
| `OverlayCardView.swift` | Draggable pinned Markdown/artifact cards (max 8 live, max 4 buttons each) emitting `overlay.action` events. |

### 2.4 Chrome Native Messaging Bridge (`browser.control` / `browser.sensitive`)

Target locations:
- Helper: `apps/softmax-mac/BrowserHost/` (small Rust or Swift binary installed
  into `Contents/Helpers/SoftmaxBrowserHost`, registering the Chrome/Arc/Brave/
  Edge/Vivaldi Native Messaging manifest under `~/Library/Application Support/<Browser>/NativeMessagingHosts/com.softmax.browser.json` only after explicit user opt-in in Settings › Connected Apps).
- Extension: `apps/browser-extension/` (Manifest V3 Chromium extension,
  Chrome Web Store ID pinned in `Resources/BrowserExtensionID.txt`):
  - Uses `chrome.tabGroups` to isolate coglet tabs beside the active tab.
  - Builds bounded ref-indexed accessibility/DOM snapshots and executes
    `browser.batch` (≤20 steps) inside the content script without extra IPC
    hops.
  - Redacts `input[type="password"]` and refuses `chrome://` / `file://` /
    blocked origins.
  - Wires the extension popup **Stop** button directly to adapter `Kill` and
    `browser.stopped`.

### 2.5 Generic MCP / Composio Bridge (`mcp.bridge` / `mcp.write`)

Target location: `apps/softmax-mac/MCPHost/` (bundled as
`Contents/Helpers/SoftmaxMCPHost`, speaking the Coglet adapter protocol over a
local `0600` Unix socket to `cogletd`):
- **Composio backend:** Fetches short-lived Composio MCP session metadata from
  the hub/auth service (vault-leased credentials only), exposes connected
  toolkits as per-tool catalog entries, and enforces explicit `account` naming
  when multiple accounts exist for one service.
- **Local MCP supervisor:** Manages user-configured local stdio MCP servers
  behind an authenticated `127.0.0.1` loopback proxy, restarts servers when
  config fingerprints change, and stops idle servers after `300 s`.
- **Approval & scrubbing middleware:** Routes `mcp.write_call` with
  `approval="person"` to a native Softmax confirmation card before dispatch,
  and scrubs all active leased secrets from tool outputs before returning
  outcomes to `cogletd`.

### 2.6 Supervised macOS Automation (`macos.automation` / `macos.step`)

Target modules under `apps/softmax-mac/Sources/SoftmaxApp/Automation/`:
- `MacOSAppDiscovery.swift`: Implements `macos.apps` using `NSWorkspace` /
  `LSApplicationWorkspace` metadata (read-only) so onboarding and Face can
  discover installed apps that have native Coglet adapters (e.g. Blender) or
  AppleScript dictionaries.
- `MacOSScriptRunner.swift`: Implements `macos.script` (`osascript` targeting
  an explicit bundle ID or `shortcuts run`), statically rejecting `System
  Events` UI scripting and `do shell script` invocations.
- `MacOSStepController.swift`: Implements `macos.step` (exclusive resource
  `macos.gui`): displays a compact consent card on the Face/Notch surface,
  rejects `com.softmax.app` and `AXSecureTextField` targets, synthesizes the
  single approved `CGEvent` step while a dedicated `Escape` event tap guards
  immediate cancellation and modifier-key release.

---

## 3. Entitlements, TCC discipline, and sound design

### Progressive TCC permissions (never bundled upfront)

| Permission | Required only for | When requested |
|---|---|---|
| Microphone (`NSMicrophoneUsageDescription`) | Voice PTT (`speech.control` / `speech.session`) | Onboarding Voice step or first Talk press |
| Input Monitoring | Global hold-to-talk key & global `Escape` | Onboarding Hotkey step (only for the qualified key API) |
| Screen Recording (`NSScreenCaptureUsageDescription`) | `screen.capture` | When user enables **Screen awareness** in Settings or accepts a one-time prompt |
| Desktop / Documents / Downloads folder access | `screen.document` | Only on explicit user opt-in for whole-document reading, per folder |
| Automation (per-app AppleEvents) | `macos.script` | macOS prompts per target app on first allowlisted script |
| Accessibility | `macos.step` and `OverlayScrollFollower` | Only when user enables **Supervised Drive** or scroll-following annotations |

### Entitlements & signing (`apps/softmax-mac/release.entitlements`)

- Hardened Runtime enabled; `com.apple.security.app-sandbox = false` (required
  for `ScreenCaptureKit`, global `CGEventTap`, Native Messaging registration,
  and helper spawning).
- `com.apple.security.cs.allow-jit = true` (required for `JavaScriptCore` JIT
  in `OverlaySketchRuntime` and `OverlayThreeKernel`).
- `com.apple.security.device.audio-input = true`,
  `com.apple.security.network.client = true`.
- Nested signing order in `apps/softmax-mac/scripts/release.py` and
  `sign-dev.sh`: sign `Contents/Helpers/*` and `Contents/Frameworks/*` first,
  then `Softmax.app`, verify with `codesign --verify --deep --strict`, notarize
  and staple DMG.

### Sound cues and observability

- Extend `SoundCues.swift` with optional, subtle cues (respecting system mute,
  Settings toggle, and ducked against active speech):
  - Async agent cues: `agent_launch`, `agent_done`, `agent_needs_you`.
  - Optional soft overlay drawing foley (off when Reduce Motion or Sound Cues
    is off).
- **Distribution & diagnostics:** Complete Sparkle EdDSA-signed appcast
  publishing (`apps/softmax-mac/scripts/sparkle-tools.sh` + `Updates.swift`),
  never interrupting active capture/playback. Any crash reporting (Sentry) or
  product telemetry MUST be explicitly opt-in/disclosed in Privacy settings and
  MUST scrub transcripts, screenshots, credentials, and URLs before upload.

---

## 4. Vertical-slice roadmap and acceptance gates

Rather than blocking user value on every adapter at once, implementation lands
as five independently shippable vertical slices. Each slice adds its own
digest-pinned catalog fragment (ADR-0022), unit/conformance suite, and real-Mac
acceptance gate:

| Slice | Scope | Primary modules / helpers | Required automated & real-Mac proofs |
|---|---|---|---|
| **S1 — Realtime Voice** | Wire `speech.session` with OpenAI Realtime + Gemini Live, `WarmEars` TTL, turn-timing diagnostics, and async handoff cues. | `Voice/*`, `coglets/face/`, hub ephemeral token route | `SpeechSessionProviderTests` (normalization, `WarmEars` no-mic invariant, `played_ms` barge-in truncation, offline fallback); real-Mac latency & acoustic barge-in proof. |
| **S2 — Screen Perception** | Add `screen.perception` (`screen.active_window`, `screen.capture`, `screen.document`) with self-window exclusion, `SettleSampler`, and private blob store. | `Screen/*`, vision gateway handle dereference | `ScreenCaptureExclusionTests` (zero Softmax pixels in capture, settle stability, private-window redaction, no raw pixels on CBOR wire, 300 s TTL purge, `screen.document` bounds). |
| **S3 — Native Overlay** | Add `display.overlay`: pointer/highlight/card first, then JSC→Core Animation 2D sketch engine, JSC→Metal 3D stage, `SpeechPosition` pacing, and `AXUIElement` scroll follower. | `Overlay/*`, `Resources/Overlay/*` | `OverlaySandboxTests` (zero-network/FS JSC isolation, 50 ms CPU cap, 120k vertex cap, float-free milli-coords, barge-in pause, `Escape` instant clear, Reduce Motion static fallback). |
| **S4 — Browser & MCP Bridges** | Ship `SoftmaxBrowserHost` + MV3 Chromium extension (`browser.*`) and `SoftmaxMCPHost` (`mcp.*` for Composio + local stdio MCP). | `BrowserHost/`, `apps/browser-extension/`, `MCPHost/` | `BrowserBridgeProtocolTests` (task tab group lifecycle, batch ≤20, password redaction, `browser.commit` consent, toolbar `Kill`); `MCPAdapterTests` (secret scrubbing, multi-account disambiguation, write approval gates). |
| **S5 — Helper Isolation, `macos.step` & Release** | Move local WAMR hosting out-of-process to `Contents/Helpers/cogletd`, add `macos.automation`/`macos.step`, and finish nested-signed notarized DMG + Sparkle appcast. | `Runtime/` (socket client), `Automation/*`, `scripts/release.py` | `HelperCrashRecoveryTests` (`SIGKILL` on `cogletd` preserves `Softmax.app`, stops audio/overlays, clean Restart); `MacOSStepConsentTests` (single-step consent, `com.softmax.app` refusal, `Escape` abort); clean-Mac notarized DMG + Sparkle upgrade proof. |

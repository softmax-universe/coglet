# Softmax for Mac — companion architecture and vertical-slice plan

Companion implementation architecture for
[ADR-0049](../adr/0049-softmax-mac-companion-adapters.md),
[screen and overlay capabilities](../../spec/capabilities/screen-overlay.md), and
[browser, MCP, and macOS capabilities](../../spec/capabilities/browser-mcp-macos.md).
Read alongside [The Softmax app](../cogent-design/softmax-app.md) and the
[Softmax Mac design package](../../apps/softmax-mac/Design/README.md).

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
│                                      # - OverlayEngine (S3a native Core Animation 2D + Metal 3D stage;
│                                      #   S3b JSC scripts/mesh builds delegated to SoftmaxOverlayWorker)
│                                      # - MacOSAutomationAdapter (allowlist-only macos.script + macos.step)
│                                      # - SoftmaxAppAdapter (ADR-0030 semantic control tree)
├── Helpers/
│   ├── cogletd                        # Rust/WAMR coglet runtime + local router/hub (0600 UDS)
│   ├── HubTransport                   # Existing iroh QUIC peer transport helper
│   ├── SoftmaxOverlayWorker           # Unprivileged zero-network/FS JSC worker for S3b (0600 UDS, allow-jit)
│   ├── SoftmaxBrowserHost             # Chrome Native Messaging host <-> 0600 UDS (peer Team ID + token auth)
│   └── SoftmaxMCPHost                 # Composio MCP client + local stdio MCP supervisor (0600 UDS)
├── Frameworks/
│   └── Sparkle.framework              # EdDSA-signed auto-updates (deferred during active audio)
└── Resources/
    ├── Assets.xcassets
    ├── Overlay/                       # Pinned zero-network 2D drawing engine + 3D geometry kernel JS
    ├── AudioCues/                     # Optional subtle async cues (launch, done, needs-you, draw foley)
    └── Catalogs/                      # Five single-namespace ADR-0022 catalogs + .sha256 pins
                                       # (screen, overlay, browser, mcp, macos)
```

### Crash, authentication & lifecycle invariants

- **Supervisor ownership & authenticated `0600` UDS (no TCP loopback):**
  `Softmax.app` launches helpers with clean environments (no inherited ambient
  API keys), pins runtime sockets inside a private `0700` directory
  (`~/Library/Application Support/Softmax/run/`), and connects exclusively over
  `0600` Unix domain sockets — never unauthenticated `127.0.0.1` TCP loopback
  ports. Every socket listener MUST authenticate connecting peers via
  `LOCAL_PEERCRED` (matching UID), `LOCAL_PEERPID` / `LOCAL_PEERTOKEN`
  code-signing verification (`SecCodeCopyGuestWithAttributes` against Softmax's
  Apple Developer Team ID and expected helper signing identifier), and a
  per-session 256-bit random bearer token rotated on every launch.
- **Fault containment:** If `cogletd`, `SoftmaxOverlayWorker`,
  `SoftmaxBrowserHost`, or `SoftmaxMCPHost` crashes, hits a watchdog limit, or
  is `SIGKILL`ed:
  1. `Softmax.app` stays alive. For `SoftmaxOverlayWorker`, the offending build
     returns `deadline_exceeded` or `resource_exhausted` and the worker respawns
     cleanly without disrupting existing layers. For `cogletd` or bridge
     helpers, `Softmax.app` immediately cancels active playback, stops
     microphone capture, clears live overlays, and aborts any in-flight
     `macos.step`.
  2. The menu bar and Face display an honest degraded/error state with a
     one-click **Restart runtime** or **Reconnect bridge** recovery action.
  3. No silent state fabrication or automatic unconfirmed replay of failed
     external writes occurs.
- **Embedded → `cogletd` WAL / catalog pin-fence migration (S5):** Because
  [ADR-0022](../adr/0022-embedded-product-catalogs.md) fences every WAL to its
  exact `(catalog pin(s), contract_profile)` pair, migrating from the in-process
  WAMR walking skeleton to `Contents/Helpers/cogletd` MUST NOT mutate or
  reopen the embedded WAL under a different catalog set or profile. Instead,
  `Softmax.app` drains or cancels pending embedded extension actions, cleanly
  closes all embedded links and stops the embedded `RuntimeService`, preserves
  the existing embedded WAL untouched as a read-only audit archive
  (`~/Library/Application Support/Softmax/wal-embedded-archive/`), never replays
  unacknowledged embedded receipts across the WAL boundary, and launches
  `cogletd` as the **sole WAL owner/writer** against a fresh explicitly selected
  WAL path with its reviewed `--contract-profile` and digest-pinned
  `--trusted-extension-catalog` artifact(s) preserved on every subsequent reopen.
  User Settings, paired hub identity, and consent preferences live outside the
  WAL and carry forward; rolling back to an embedded build never corrupts or
  reopens the `cogletd` WAL.
- **Clean shutdown:** On `⌘Q` or menu **Quit**, `Softmax.app` stops capture and
  playback, dismisses overlays, terminates `SoftmaxOverlayWorker`, closes
  browser task tabs not marked `keep`, terminates child MCP servers, and
  cleanly shuts down `cogletd` before exit.

---

## 2. Subsystem blueprints

### 2.1 Dual-provider Realtime Voice (`speech.session`)

Target modules under `apps/softmax-mac/Sources/SoftmaxApp/Voice/`:

| File | Responsibility |
|---|---|
| `RealtimeSessionManager.swift` | Owns the active `speech.session` lifecycle, short-lived ephemeral token fetch from the hub/auth endpoint, and route selection (`openai_realtime` vs `gemini_live` vs `local_mac`). |
| `OpenAIRealtimeTransport.swift` | Direct WebSocket client to `wss://api.openai.com/v1/realtime`, streaming mono 24 kHz PCM16 from `FaceAudioKit`, sending explicit turn-commit on PTT release, handling server tool calls, and sending `conversation.item.truncate` at exact `played_ms` on barge-in. |
| `GeminiLiveTransport.swift` | Direct WebSocket client to `BidiGenerateContentConstrained`, supporting bidirectional audio plus optional single-frame on-demand `screen.capture` JPEG attachment ONLY when both `screen.perception` AND the user's separate explicit **Cloud screen sharing** opt-in (naming Google Gemini Live) are enabled, with a visible on-screen badge per attached frame. |
| `WarmEarsController.swift` | Keeps the selected realtime transport pre-warmed while the user is active (bounded idle TTL, default `120 s`), tearing it down cleanly on idle expiry, sleep, or network drop. **Never opens the microphone during pre-warm.** |
| `TurnTimingRecorder.swift` | Captures monotonic timestamps (`key_down`, `capture_start`, `key_up`, `first_audio`, `playback_end`, `barge_in`) into redacted local diagnostics (`OneBrain`-style timing HUD behind Advanced settings). |

Key integration rules:
- Reuses `surfaces/face-mac/` (`FaceAudioKit`, `VoiceProcessingIO`/AEC,
  `FacePlaybackSession`, `RuntimeSpeechPlayback`) — no duplicate `AVAudioEngine`.
- Every provider event normalizes into the exact `speech.start`,
  `speech.partial`, `speech.end`, `speech.position`, `speech.barge_in`, and
  `speech.tool_call` envelopes of [spec/capabilities/speech.md](../../spec/capabilities/speech.md).
- Cloud screen-frame egress is strictly opt-in and never implied by local
  `screen.perception` or voice-only realtime audio; when disabled, turns run
  audio-only and never upload screen pixels.
- When offline or when token minting fails, degrades transparently to local
  on-Mac speech (or text input in the conversation panel) and shows the actual
  active mode in the menu bar and Audio settings.

### 2.2 On-demand Screen & Document Perception (`screen.perception`)

Target modules under `apps/softmax-mac/Sources/SoftmaxApp/Screen/`:

| File | Responsibility |
|---|---|
| `ScreenCaptureAdapter.swift` | Implements `screen.active_window` and `screen.capture` using `ScreenCaptureKit` (`screen.catalog.v1.json`). Requests Screen Recording TCC only when the user enables screen context. |
| `SoftmaxWindowExclusion.swift` | Maintains the live set of all `NSWindow`/`NSPanel` window numbers owned by `Softmax.app` and builds `SCContentFilter` excluding them from every capture. |
| `FrameSettleSampler.swift` | Bounded `0..250 ms` frame-stability sampler that avoids capturing mid-scroll or mid-transition frames. |
| `PrivateFrameStore.swift` | Owner-scoped ephemeral blob cache (memory-first with `0600` spill, 300 s TTL, max 16 live frames), binding each 32-hex `frame_id` + SHA-256 to `(owner_coglet_id, grant_epoch, provider_egress_epoch)`, verifying owner + grant epoch + explicit cloud-egress opt-in on dereference, and purging cached frames + cancelling in-flight cloud uploads immediately on `screen.revoked` or quit. |
| `ActiveDocumentReader.swift` | Implements `screen.document`: reads `AXDocument` from the frontmost window and extracts bounded text (`PDFKit` for PDFs, UTF-8 text/markdown/CSV parsers), respecting per-folder macOS TCC and hard `65,536`-byte / `32`-page limits. |

### 2.3 Zero-WebView Native Overlay (`overlay.control`)

Target modules under `apps/softmax-mac/Sources/SoftmaxApp/Overlay/` and helper
`apps/softmax-mac/OverlayWorker/` (backed by `overlay.catalog.v1.json`,
exclusive resource `overlay.surface`):

| File / Helper | Responsibility |
|---|---|
| `OverlayWindowManager.swift` | Manages one transparent, non-activating `.screenSaver`-level `NSPanel` (`.canJoinAllSpaces`) per display, registered with `SoftmaxWindowExclusion`. |
| `OverlayPointerStage.swift` | **S3a (in-process, zero JS):** Renders smooth companion cursor flight, region highlights (`circle`, `underline`, `box`, `arrow`), and declarative `marks_v1` 2D sketches in Core Text + Core Animation; clamps `RectMilli` `x + w` / `y + h` to `10000` (display edge) and collapses animations under Reduce Motion. |
| `OverlayWorkerSupervisor.swift` | **S3b supervisor:** Launches and supervises `Contents/Helpers/SoftmaxOverlayWorker` over a `0600` UDS with hard OS wall-clock watchdogs (`50 ms` 2D / `500 ms` 3D) and RSS/footprint limits (`64 MB` 2D / `256 MB` 3D). `SIGKILL`s and cleanly respawns the worker on breach, returning `deadline_exceeded` or `resource_exhausted` without affecting `Softmax.app`. |
| `Contents/Helpers/SoftmaxOverlayWorker` | **S3b unprivileged worker:** Hosts zero-network, zero-FS, zero-TCC **JavaScriptCore (`JSC`)** contexts running the pinned 2D `script_v1` drawing runtime (`Resources/Overlay/draw-engine.js` + `draw-native.js`) and the tree-shaken 3D geometry builder (`Resources/Overlay/three-core.js` + `three-parts.js`) from closed typed `OverlayFigurePart` params, emitting bounded draw commands (≤2,048 marks) or typed mesh buffers (`MAX_VERTICES = 120,000` per part, `32` parts per scene). |
| `OverlayMetalStageView.swift` | Native `MTKView` / `CAMetalLayer` renderer displaying validated typed mesh buffers from `SoftmaxOverlayWorker` inside a draggable, orbitable floating card. |
| `OverlayScrollFollower.swift` | Optional `AXUIElement` scroll watcher translating window-anchored highlights/sketches by live scroll deltas and hiding them if the target window closes. |
| `OverlaySpeechPacer.swift` | Subscribes to native `speech.position` and `speech.barge_in` to pace stroke reveals against speech beats and pause cleanly on interruption. |
| `OverlayCardView.swift` | **S3a (in-process, zero JS):** Draggable pinned Markdown/artifact cards (max 8 live, max 4 buttons each) emitting `overlay.action` events. |

### 2.4 Chrome Native Messaging Bridge (`browser.control` / `browser.sensitive`)

Target locations (backed by `browser.catalog.v1.json`):
- Helper: `apps/softmax-mac/BrowserHost/` (small Rust or Swift binary installed
  into `Contents/Helpers/SoftmaxBrowserHost`, communicating with
  `Softmax.app` / `cogletd` over a `0600` UDS — never a `127.0.0.1` TCP port —
  reading the per-session 256-bit bearer token from `0600`
  `~/Library/Application Support/Softmax/run/browser.token` written on launch
  while the server independently enforces `LOCAL_PEERCRED` + `LOCAL_PEERTOKEN`
  code-signing verification).
  Installs each browser's Native Messaging manifest under
  `~/Library/Application Support/<Browser>/NativeMessagingHosts/com.softmax.browser.json`
  ONLY while that browser is paired (automatic for an installed, pinned browser
  unless turned off in Settings › Connected Apps; ADR-0056), pinning ONLY
  that browser's exact store extension ID in `allowed_origins` (Chrome Web Store
  ID for Chrome/Arc/Brave/Vivaldi; Edge Add-ons ID for Edge; zero wildcards or
  dev IDs in release builds) and verifying parent-browser signing identity.
- Extension: `extension/` in
  [chromelet](https://github.com/softmax-universe/chromelet) (Manifest V3 Chromium extension):
  - Uses `chrome.tabGroups` to isolate coglet tabs beside the active tab.
  - Builds bounded ref-indexed accessibility/DOM snapshots, runs host-owned
    `browser.extract` extractors (no arbitrary guest JS `browser.eval` under
    `browser.control`), and executes `browser.batch` (≤20 steps) inside the
    content script's isolated world.
  - Enforces the host-side sensitive-effect barrier on every `browser.batch`
    step: refuses password/OTP/passkey/payment fields, form submits (`submit`,
    `Enter` in form), file uploads, sensitive verbs/origins, and cross-origin
    iframes (`elementsFromPoint` hit-testing for `click_at`/`drag_at`).
  - Requires host-enforced native confirmation card on every `browser.commit`
    (no guest `confirm_mode: "preapproved"` waiver).
  - Refuses non-`http(s)` schemes (`chrome://`, `file://`, `javascript:`,
    `data:`) and blocked origins.
  - Wires the extension popup **Stop** button directly to adapter `Kill` and
    `browser.stopped`.

#### Field lessons from Loopy (open design work)

`softmax-universe/loopy` ships a working MV3 browser assistant (side panel,
command bar, voice, on-device policy, episode learning). Running it end to end
surfaced gaps this blueprint does not yet cover. They are not normative until
promoted through the spec; details, rationale and acceptance criteria are in
[docs/ideas/loopy-browser-agent-lessons.md](../ideas/loopy-browser-agent-lessons.md)
([#346](https://github.com/softmax-universe/coglet/issues/346)).

- **No silent tasks.** Every browser task ends with a typed, user-visible
  reason, including tasks that fail before their first `browser.*` operation
  (inference unavailable, credential rejected, budget exhausted). In Loopy a
  revoked provider key produced zero-step `NotFulfilled` episodes with no
  stated cause.
- **Deep health.** Browser status reports native host, extension, origin grant
  and inference-route credential health before a task starts, not only that
  the process is listening.
- **In-browser steering, no authority.** An optional side panel shows the live
  step transcript and sends mid-task corrections as typed events. It shares
  the toolbar's `Kill`, cannot begin a task, and cannot approve a
  `browser.commit`; consent stays on the native card.
- **Hosted placement.** For coglets on Softmax infrastructure, `Softmax.app`
  relays over one outbound authenticated hub connection; the extension never
  opens a runtime socket, and consent stays local.
- **Episodes reference frames by handle.** Browser traces used for learning
  carry `frame_id`/`sha256`, never inline pixels (Loopy's inline JPEG arrays
  reach 6 to 14 MB per episode).

Loopy also confirms three existing choices by counterexample, which should not
be relaxed for setup convenience: the barrier runs in the extension executor
(Loopy gates only in its backend, and its executor submits forms on `Enter`
unchecked); per-origin optional host permissions without `debugger` (Loopy
requests `<all_urls>` plus `debugger`); and Native Messaging over a `0600` UDS
(Loopy listens on an unauthenticated loopback WebSocket that accepts any
`localhost` origin by default).

### 2.5 Generic MCP / Composio Bridge (`mcp.bridge` / `mcp.write`)

Target location: `apps/softmax-mac/MCPHost/` (bundled as
`Contents/Helpers/SoftmaxMCPHost`, backed by `mcp.catalog.v1.json`, speaking the
Coglet adapter protocol over a private `0600` Unix domain socket with peer UID /
Team ID + per-session bearer token authentication — never exposing a `127.0.0.1`
TCP loopback proxy):
- **Composio backend:** Fetches short-lived Composio MCP session metadata from
  the hub/auth service (vault-leased credentials only), enforces explicit
  `account` naming when multiple accounts exist for one service, and maps tools
  through a host-owned, `schema_sha256`-pinned manifest.
- **Local stdio MCP supervisor:** Spawns user-allowlisted local stdio MCP
  servers directly over stdio pipes (or private `0600` UDS) with clean
  environments, restarts servers when config fingerprints change, and reaps
  idle servers after `300 s`.
- **Host-classified manifest, approval & scrubbing middleware:** Never trusts
  server self-declared hints (`readOnlyHint`); unknown or schema-changed tools
  fail closed (`permission_denied`) until reviewed. Validates bounded
  `args_json` against the tool's pinned JSON Schema, unconditionally routes
  every `mcp.write_call` (`approval: "person"`) to a native Softmax confirmation
  card (no `"kernel"` approval or policy waiver), and scrubs all active leased
  secrets from tool outputs before returning `result_json` to `cogletd`.

### 2.6 Supervised macOS Automation (`macos.automation` / `macos.step`)

Target modules under `apps/softmax-mac/Sources/SoftmaxApp/Automation/` (backed
by `macos.catalog.v1.json`):
- `MacOSAppDiscovery.swift`: Implements `macos.apps` using `NSWorkspace` /
  `LSApplicationWorkspace` metadata (read-only) so onboarding and Face can
  discover installed apps that have native Coglet adapters (e.g. Blender) or
  AppleScript dictionaries.
- `MacOSScriptRunner.swift`: Implements allowlist-only `macos.script` (either
  user-allowlisted Shortcuts by exact name via `shortcuts run` or host-reviewed
  parameterized AppleScript templates by `template_id` targeting an allowlisted
  bundle ID — never arbitrary guest-authored AppleScript text and never relying
  on bypassable regex blacklisting). Enforces a 30 s execution deadline
  (`deadline_exceeded`) and refuses Softmax self-targets and
  `com.apple.systemevents`.
- `MacOSStepController.swift`: Implements `macos.step` (exclusive resource
  `macos.gui`): displays a compact consent card on the Face/Notch surface
  requiring **explicit individual approval for every step** (no multi-step
  session waiver), rejects Softmax self-targets by PID/process group +
  `com.softmax.` bundle-ID prefix + Apple Developer Team ID signing check,
  rejects `AXSecureTextField` targets, and synthesizes the single approved
  `CGEvent` step while a dedicated `Escape` event tap guards immediate
  cancellation and modifier-key release.

---

## 3. Entitlements, TCC discipline, and sound design

### Progressive TCC permissions (never bundled upfront)

| Permission | Required only for | When requested |
|---|---|---|
| Microphone (`NSMicrophoneUsageDescription`) | Voice PTT (`speech.control` / `speech.session`) | Onboarding Voice step or first Talk press |
| Input Monitoring | Global hold-to-talk key & global `Escape` | Onboarding Hotkey step (only for the qualified key API) |
| Screen Recording (`NSScreenCaptureUsageDescription`) | `screen.capture` | When user enables **Screen awareness** in Settings or accepts a one-time prompt (separate opt-in still required for cloud egress) |
| Desktop / Documents / Downloads folder access | `screen.document` | Only on explicit user opt-in for whole-document reading, per folder |
| Automation (per-app AppleEvents) | `macos.script`, `music.*` | macOS prompts per target app on the first allowlisted script template, or the first music request to that player |
| Accessibility | `macos.step` and `OverlayScrollFollower` | Only when user enables **Supervised Drive** or scroll-following annotations |

### Entitlements & signing (`apps/softmax-mac/release.entitlements`)

- **Main `Softmax.app` binary:** Hardened Runtime enabled;
  `com.apple.security.app-sandbox = false` (required for `ScreenCaptureKit`,
  global `CGEventTap`, Native Messaging registration, and helper spawning);
  `com.apple.security.device.audio-input = true`;
  `com.apple.security.network.client = true`. **`com.apple.security.cs.allow-jit`
  is NOT granted to `Softmax.app`.**
- **`Contents/Helpers/SoftmaxOverlayWorker`:** Separate minimal entitlements
  file granting `com.apple.security.cs.allow-jit = true` ONLY to the
  unprivileged JSC worker (no network client entitlement, no audio/screen/
  automation entitlements).
- Nested signing order in `apps/softmax-mac/scripts/release.py` and
  `sign-dev.sh`: sign `Contents/Helpers/*` (`cogletd`, `HubTransport`,
  `SoftmaxOverlayWorker`, `SoftmaxBrowserHost`, `SoftmaxMCPHost`) and
  `Contents/Frameworks/*` first, then `Softmax.app`, verify with
  `codesign --verify --deep --strict`, notarize and staple DMG.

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
as five independently shippable vertical slices. Prior to native slice
qualification, the companion schemas, golden fixtures, and single-namespace
ADR-0022 catalogs (`spec/messages/{screen,overlay,browser,mcp,macos}.{cddl,schema.json}`,
`spec/fixtures/{screen,overlay,browser,mcp,macos}/cases.json`,
`apps/softmax-mac/Resources/Catalogs/*.catalog.v1.{json,sha256}`) MUST pass
`python3 spec/tests/build_companion.py --check`, `codegen/run --check`,
`python3 -m unittest spec/tests/test_companion.py`, and
`cargo test --test integration -p coglet-runtime ` (including the security -- companion_catalogs::
schema tightenings noted in [ADR-0049](../adr/0049-softmax-mac-companion-adapters.md#verification)).
Each slice then adds its native implementation, unit/conformance suite, and
real-Mac acceptance gate:

| Slice | Scope | Primary modules / helpers | Required automated & real-Mac proofs |
|---|---|---|---|
| **S1 — Realtime Voice** | Wire `speech.session` with OpenAI Realtime + Gemini Live, `WarmEars` TTL, explicit cloud screen-egress opt-in gate, turn-timing diagnostics, and async handoff cues. | `Voice/*`, `coglets/face/`, hub ephemeral token route | `SpeechSessionProviderTests` (normalization, `WarmEars` no-mic invariant, cloud screen-egress refusal when opt-in is off, `played_ms` barge-in truncation, offline fallback); real-Mac latency & acoustic barge-in proof. |
| **S2 — Screen Perception** | Add `screen.perception` (`screen.catalog.v1.json`: `screen.active_window`, `screen.capture`, `screen.document`) with self-window exclusion, `SettleSampler`, and private blob store. | `Screen/*`, vision gateway handle dereference | `ScreenCaptureExclusionTests` (zero Softmax pixels in capture, settle stability, private-window redaction, no raw pixels on CBOR wire, 300 s TTL purge, `screen.document` bounds, cloud-egress opt-in check). |
| **S3 — Native Overlay** | Add `overlay.control` (`overlay.catalog.v1.json`, exclusive resource `overlay.surface`): **S3a** native zero-JS pointer/highlight/card/`marks_v1` first; **S3b** out-of-process `SoftmaxOverlayWorker` (`0600` UDS) for `script_v1` + closed typed 3D geometry → Metal stage, `SpeechPosition` pacing, and `AXUIElement` scroll follower. | `Overlay/*`, `OverlayWorker/`, `Resources/Overlay/*` | `OverlaySandboxTests` (S3a zero-JS rendering; S3b `SoftmaxOverlayWorker` zero-network/FS isolation, `50 ms`/`500 ms` `SIGKILL` watchdog returning `deadline_exceeded` + RSS cap returning `resource_exhausted` without UI crash, 120k vertex cap, float-free `0..10000` milli-coords with overflow clamping, barge-in pause, `Escape` instant clear, Reduce Motion static fallback). |
| **S4 — Browser & MCP Bridges** | Ship `SoftmaxBrowserHost` + MV3 Chromium extension (`browser.catalog.v1.json`) and `SoftmaxMCPHost` (`mcp.catalog.v1.json` for Composio + local stdio MCP), both over `0600` UDS with peer auth. | `BrowserHost/`, `extension/` in chromelet, `MCPHost/` | `BrowserBridgeProtocolTests` (`0600` UDS + peer Team ID/token auth, per-browser pinned `allowed_origins`, task tab groups, batch ≤20 with host refusal of password/submit/sensitive/cross-origin-iframe targets, mandatory host-enforced `browser.commit` confirmation with no guest waiver, toolbar `Kill`); `MCPAdapterTests` (`0600` UDS + peer auth, host-pinned `schema_sha256` manifest ignoring server self-declared read hints, secret scrubbing, multi-account disambiguation, mandatory `"person"` approval on `mcp.write_call`). |
| **S5 — Helper Isolation, `macos.step` & Release** | Move local WAMR hosting out-of-process to `Contents/Helpers/cogletd` with clean WAL cutover (archiving embedded WAL untouched), add `macos.automation`/`macos.step` (`macos.catalog.v1.json`), and finish nested-signed notarized DMG + Sparkle appcast. | `Runtime/` (socket client + WAL cutover), `Automation/*`, `scripts/release.py` | `HelperCrashRecoveryTests` (`SIGKILL` on `cogletd` preserves `Softmax.app`, stops audio/overlays, clean Restart; WAL cutover preserves embedded archive and enforces `(catalog pin, contract_profile)` fence); `MacOSStepConsentTests` (per-step consent with no session waiver, Team ID + `com.softmax.` prefix + PID self-target refusal, allowlist-only `macos.script`, `Escape` abort); clean-Mac notarized DMG (`allow-jit` only on `SoftmaxOverlayWorker`) + Sparkle upgrade proof. |

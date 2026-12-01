# ADR-0049: Softmax Mac companion adapters and helper-process isolation

- Status: Proposed (design and capability contracts; implementation qualification separate)
- Date: 2026-11-30
- Authors: David Bloomin (direction), Antigravity
- Related PR: recorded in the accepting review
- Supersedes / superseded by: none; additive companion adapter contracts and `apps/softmax-mac` architecture extending [ADR-0007](0007-surface-speech.md), [ADR-0010](0010-speech-heard-truncation-and-work-handoff.md), [ADR-0022](0022-embedded-product-catalogs.md), [ADR-0030](0030-softmax-app-surface.md), and [ADR-0040](0040-hubs-and-coglets-on-unforged.md)

## Context

`apps/softmax-mac/` currently ships a menu-bar walking skeleton that runs one
pinned, model-free `speech-echo` fixture on an in-process WAMR runtime using
local `AVSpeechSynthesizer` audio. Meanwhile, the target Mac companion
experience described in [The Softmax app](../cogent-design/softmax-app.md),
[App integration](../cogent-design/app-integration.md), and
[Secrets and adapters](../cogent-design/secrets.md) requires Softmax on macOS to
feel immediate, screen-aware, spatially expressive, and useful across the user's
existing browser, SaaS tools, and desktop apps — **without** giving up Coglet's
core guarantees:

1. Wasm-sandboxed coglets (WAMR/Wasmtime) with explicit per-operation grants and
   exclusive resources.
2. Deterministic, float-free, binary-free CBOR control envelopes and replayable
   step journals ([common conventions](../../spec/conventions.md)).
3. Strict secret isolation: credentials and OAuth tokens live only in adapters
   and the key store, never inside coglet files, logs, or traces
   ([ADR-0038](0038-private-observation-ownership.md),
   [Secrets and adapters](../cogent-design/secrets.md)).
4. Honest UI and explicit user consent: no continuous unrequested recording, no
   silent fallback to cloud processing, and no unwired controls
   ([Softmax for Mac design](../design/softmax-app.md)).

In addition, `apps/softmax-mac/README.md` currently documents a known fault
boundary: embedding WAMR in-process inside `Softmax.app` means a process-fatal
abort, `SIGSEGV`, OOM, or C-level fault terminates the entire Mac app.

To close the gap between the strong protocol foundation and an immediately
compelling daily Mac companion, we need concrete, implementable capability
contracts and a vertical-slice architecture for the six OS-edge surfaces that
make a desktop companion work in practice.

## Decision

We adopt six additive companion adapter contracts — provisioned via
[ADR-0022](0022-embedded-product-catalogs.md) digest-pinned trusted extension
catalogs using the existing two-component `capability-name` grammar — together
with helper-process isolation for the local runtime and bridges. Frozen
`spec-v0` files (`bindings.json`, `bindings.md`, `conventions.md`, `abi.md`,
and `surface-0.1` fixtures) remain unchanged.

### 1. Dual-provider realtime voice over `speech.session`

Implement [spec/capabilities/speech.md](../../spec/capabilities/speech.md)
`speech.session` in `apps/softmax-mac` with two allowlisted cloud
speech-to-speech routes behind the same semantic adapter boundary:

- **OpenAI Realtime API** (WebSocket speech-to-speech, ephemeral short-lived
  session token minted by the hub/auth service).
- **Google Gemini Live API** (bidirectional streaming WebSocket, ephemeral
  short-lived constrained token, optionally carrying on-demand screen frames
  over the same media transport when `screen.observe` is also granted).

Key operational rules:

- **Pre-warming (`WarmEars`):** While the user is active and `speech.session` is
  enabled in Settings, the adapter MAY pre-warm the provider transport using a
  bounded idle TTL (default 120 s, configurable by policy) so push-to-talk
  key-down pays no handshake or token-minting delay. Pre-warming never opens the
  microphone before explicit PTT activation.
- **Turn timing & honest playback:** The adapter records per-turn monotonic
  timing diagnostics (key-down → capture-start → key-up → first-audio →
  playback-end) locally and continues to enforce [ADR-0010](0010-speech-heard-truncation-and-work-handoff.md)
  heard-only truncation and instant local barge-in reflex.
- **Non-verbal async cues:** Long-running tool handoffs (`do(app, request)`)
  immediately return `"started"` to the realtime session and emit optional,
  synthesized/bundled subtle cues (`agent_launch`, `agent_done`,
  `agent_needs_you`) ducked against speech and respecting system mute.

### 2. On-demand screen & whole-document perception (`screen.perception`)

Add the proposed [screen and overlay capability spec](../../spec/capabilities/screen-overlay.md)
covering on-demand visual and document context:

- **Strict on-demand capture (`screen.capture`):** Uses `ScreenCaptureKit` only
  upon explicit PTT capture or a granted read/action. Continuous background
  recording is forbidden.
- **Self-window exclusion & settle sampling:** Excludes all Softmax-owned
  `NSWindow`/`NSPanel` instances (Face, orb, HUD, overlays) via
  `SCContentFilter`, and runs a bounded `SettleSampler` (up to 250 ms) so active
  scrolls or window transitions settle before snapping the frame.
- **No raw pixels on the CBOR wire:** Captured frames are stored in a private,
  short-lived, owner-scoped local blob cache and referenced in CBOR envelopes by
  opaque handle and SHA-256 digest (plus integer screen/window geometry and
  active application bundle ID/title). Media-capable providers or vision
  capabilities dereference handles out-of-band under the same owner grant.
- **Whole-document reading (`screen.document`):** Separate opt-in capability
  reading the backing file of the frontmost document window (via AX document URL
  + `PDFKit` / plain-text extraction) so a coglet can inspect an entire PDF or
  file rather than only the visible viewport, bounded by strict byte/page caps
  and explicit macOS folder TCC permissions.

### 3. Zero-WebView native screen overlay (`display.overlay`)

Add the proposed `display.overlay` capability in
[spec/capabilities/screen-overlay.md](../../spec/capabilities/screen-overlay.md)
with exclusive resource `display.overlay`:

- **Transparent non-activating overlay panels:** Full-display `NSPanel` windows
  at `.screenSaver` level with `.canJoinAllSpaces` that never steal keyboard
  focus and are excluded from `ScreenCaptureKit`.
- **Two zero-WebView native renderers:**
  - **2D sketching, pointers, highlights & pinned cards:** Executed inside a
    sandboxed, zero-network, zero-filesystem **JavaScriptCore (`JSC`)** context
    with a minimal virtual SVG/drawing DOM measured via **Core Text** and
    drained directly to **Core Animation (`CALayer`)** strokes and cards.
  - **3D interactive diagrams:** Computed on a dedicated background **JSC**
    geometry queue (producing typed vertex/normal/UV/index buffers, hard-capped
    at **120,000 vertices per part**) and rendered natively with **Apple
    Metal**.
- **Speech pacing, scroll-following & barge-in:** Drawing beats pace against
  `speech.position` milestones, follow scrolling windows via `AXUIElement`
  observation where available, pause cleanly on `speech.barge_in`, and support
  live part-ID edits (`recolor`, `move`, `scale`, `erase`, `undo`) and immediate
  `Escape` dismissal.
- **Float-free wire coordinates:** All wire coordinates use integer points or
  milli-normalized display units (`0..10000`) to obey
  [common conventions](../../spec/conventions.md#encoding).

### 4. Signed-in Chromium browser adapter (`browser.control` / `browser.sensitive`)

Add the proposed browser capability in
[spec/capabilities/browser-mcp-macos.md](../../spec/capabilities/browser-mcp-macos.md):

- **Native Messaging architecture:** A signed Chromium extension (Chrome, Arc,
  Brave, Edge, Vivaldi) paired with a small bundled native messaging helper
  (`Contents/Helpers/SoftmaxBrowserHost`) communicating over an authenticated
  `127.0.0.1` loopback bridge.
- **Task tab groups:** Agents act in background tabs inside a named task tab
  group beside the user's tab (or join the active tab when explicitly requested),
  auto-closing scratch tabs at turn end while keeping `result` or `waiting`
  tabs.
- **Low-round-trip verbs:** Exposes ref-based accessibility/DOM snapshots
  (`browser.snapshot`), text/table extraction (`browser.extract`), batched UI
  operations up to 20 steps (`browser.batch`), scoped page JS readbacks, and
  coordinate fallback (`browser.screenshot` + coordinate actions) for canvas
  surfaces.
- **Safety boundary:** Separates read/navigation (`browser.control`) from
  irreversible actions (`browser.sensitive`: submit, post, send, purchase,
  delete), enforces per-origin allow/deny rules, never reads passwords/2FA codes
  (pausing with `waiting` for the user to type them), and binds the extension's
  toolbar Stop button directly to the adapter `Kill` off-switch.

### 5. Generic MCP / Composio SaaS adapter (`mcp.bridge` / `mcp.write`)

Formalize the MCP and Composio bridge proposed in
[Secrets and adapters](../cogent-design/secrets.md#the-mcp-adapter) in
[spec/capabilities/browser-mcp-macos.md](../../spec/capabilities/browser-mcp-macos.md):

- **Dual backend, one adapter surface:** Wraps both managed Composio OAuth
  toolkits (Gmail, Calendar, Google Docs, Linear, Jira, Slack, HubSpot, etc.)
  and local stdio-to-HTTP MCP servers behind a single helper process
  (`Contents/Helpers/SoftmaxMCPHost`) mounted into `/net/<adapter>/`.
- **Vault-only credentials & scrubbing:** OAuth tokens and API keys stay in the
  adapter/vault and are scrubbed from every tool outcome before event emission.
- **Effect-tiered grants:** Distinguishes read/draft operations (`mcp.bridge`)
  from external writes (`mcp.write`: send email, post message, delete/archive,
  spend money), requiring explicit `person` or `kernel` approval for irreversible
  writes and surfacing multi-account disambiguation explicitly.

### 6. Supervised macOS GUI fallback (`macos.automation` / `macos.step`) and helper-process runtime isolation

1. **Action hierarchy for unadapted Mac apps**
   ([spec/capabilities/browser-mcp-macos.md](../../spec/capabilities/browser-mcp-macos.md)):
   - First: native structured Coglet adapter or MCP/Browser adapter.
   - Second: app's own scripting interface (`macos.script`: allowlisted
     AppleScript / Shortcuts commands).
   - Last resort: single-step supervised GUI action (`macos.step`, exclusive
     resource `macos.gui`, separate high-privilege catalog entry analogous to
     `softmax.app_sensitive` in [ADR-0030](0030-softmax-app-surface.md)) showing
     a consent card before acting and aborting immediately on global `Escape`.
   - Blind `System Events` / `cliclick` UI scripting is forbidden.
2. **Helper-process isolation (`Contents/Helpers/`):**
   - Migrate `apps/softmax-mac` from in-process WAMR execution to a bundled
     `Contents/Helpers/cogletd` helper process over a private `0600` Unix domain
     socket (matching the existing `HubTransport` helper pattern), alongside
     `SoftmaxBrowserHost` and `SoftmaxMCPHost`.
   - A guest or C-level runtime fault, OOM, or `SIGSEGV` in `cogletd` or a
     bridge helper can no longer terminate `Softmax.app`; the app observes socket
     loss, cancels active audio/overlay output, and offers clean Restart
     recovery.

### Explicit non-goals & preserved boundaries

- **No unsandboxed shell/JS agent harness:** Coglets remain Wasm-sandboxed
  policies running under WAMR/Wasmtime with deterministic journals and replay.
  Only the OS-edge I/O adapters run natively in Swift/Rust helpers.
- **No Accessibility scraping of Softmax's own UI:** Self-observation and
  control of `Softmax.app` remain exclusively under
  [ADR-0030](0030-softmax-app-surface.md)'s closed semantic control tree.
- **No fabricated state or silent cloud switches:** Unwired features are not
  presented as active; missing permissions or offline hubs fail honestly.
- **No wire break to `spec-v0`:** All new operations use valid two-component
  `capability-name` identifiers inside ADR-0022 product extension catalogs and
  keep `surface-0.1` and `surface-0.2` peers unaffected.

## Alternatives

- **Embed an unsandboxed Bun/Node agent runtime in `Softmax.app`:** Fast to
  prototype, but discards Wasm isolation, deterministic replay, per-operation
  capability grants, and safe policy patching by `Factory`/`Optimizer`.
- **Render 2D/3D screen overlays inside `WKWebView`:** Simpler initial JS glue,
  but adds multi-hundred-megabyte WebContent processes, noticeable first-paint
  latency on overlay summon, focus/transparency quirks across Spaces, and a
  broader attack surface than zero-network JSC → Core Animation/Metal.
- **Use headless Playwright for web automation:** Cannot reuse the user's
  authenticated sessions without exporting cookies, breaks on 2FA/passkeys, and
  hides agent actions from the user instead of showing live tabs in a task
  group.
- **Wait for every SaaS and Mac app to ship a bespoke Coglet adapter:**
  Architecturally pure, but leaves the Mac app unable to help with everyday
  email, calendar, browser, and desktop workflows during early adoption.
- **Keep WAMR in-process inside `Softmax.app`:** Saves one local socket hop, but
  leaves the UI app exposed to C/WAMR crash-all faults and makes multi-coglet
  isolation harder.

## Consequences

- **Architecture & implementation:** Full module layout, entitlements, resource
  budgets, and a 5-slice implementation roadmap (S1–S5) are documented in
  [Softmax Mac companion architecture](../design/softmax-mac-companion-architecture.md).
- **Compatibility:** Existing `surface-0.1` and `surface-0.2` adapters, Echo
  Dot/EO1 bodies, and `speech-echo` tests remain completely unaffected; each new
  capability is optional and discovered through standard `Capabilities` /
  `Grants` negotiation.
- **Security & privacy:** Adds Screen Recording (`ScreenCaptureKit`), optional
  Desktop/Documents/Downloads access (only for `screen.document`), optional
  Automation/Accessibility (only for `macos.script`/`macos.step` and overlay
  scroll-following), and Chrome Native Messaging (explicit extension install).
  Each permission is requested only on explicit user opt-in for that capability,
  never bundled as a mandatory first-run gate.
- **Operations:** Bundling `cogletd`, `SoftmaxBrowserHost`, and `SoftmaxMCPHost`
  requires nested Developer ID code signing (helpers signed before outer app)
  and notarization checks in `apps/softmax-mac/scripts/release.py`.

## Verification

This ADR is design- and spec-only; implementation qualification is tracked per
vertical slice in
[Softmax Mac companion architecture](../design/softmax-mac-companion-architecture.md#4-vertical-slice-roadmap-and-acceptance-gates):

- **Docs & link integrity:** `bash scripts/check-assets.sh` and offline
  `lychee --offline --include-fragments './**/*.md'` pass with zero broken
  links/anchors; `docs/cogent-design/render.py` outputs match committed HTML.
- **S1 (Realtime voice):** `SpeechSessionProviderTests` (OpenAI + Gemini Live
  normalization, `WarmEars` TTL without mic open, barge-in truncation, offline
  fallback to local STT/TTS) + real-Mac acoustic/latency proof.
- **S2 (Screen perception):** `ScreenCaptureExclusionTests` (self-window filter,
  `SettleSampler`, private handle redaction, no raw pixels on CBOR wire,
  `screen.document` bounds).
- **S3 (Native overlay):** `OverlaySandboxTests` (zero-network JSC isolation,
  120k vertex cap, float-free coordinate validation, `SpeechPosition` pacing,
  `Escape` kill switch, Reduce Motion fallback).
- **S4 (Browser & MCP):** `BrowserBridgeProtocolTests` (tab-group isolation,
  batch ≤20 cap, sensitive action consent, toolbar `Kill`), `MCPAdapterTests`
  (secret scrubbing, per-tool grants, write approval gates).
- **S5 (Helper isolation & `macos.step`):** `HelperCrashRecoveryTests` (SIGKILL
  on `cogletd` leaves `Softmax.app` alive, stops audio/overlays, and recovers on
  Restart), `MacOSStepConsentTests` (single-step confirmation, Escape abort,
  nested helper signing verification).

## Approval

Pending independent review and the accepting PR.

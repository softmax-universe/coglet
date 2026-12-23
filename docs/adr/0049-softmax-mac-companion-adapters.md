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
   ([Softmax for Mac design](../../apps/softmax-mac/Design/README.md)).

In addition, `apps/softmax-mac/README.md` currently documents a known fault
boundary: embedding WAMR in-process inside `Softmax.app` means a process-fatal
abort, `SIGSEGV`, OOM, or C-level fault terminates the entire Mac app.

To close the gap between the strong protocol foundation and an immediately
compelling daily Mac companion, we need concrete, implementable capability
contracts and a vertical-slice architecture for the six OS-edge surfaces that
make a desktop companion work in practice.

## Decision

We adopt six additive companion adapter contracts — built-in `speech.session`
plus five product extension families provisioned via
[ADR-0022](0022-embedded-product-catalogs.md) digest-pinned trusted extension
catalogs — together with helper-process isolation for the local runtime,
untrusted script/geometry workers, and external bridges. Frozen `spec-v0` files
(`bindings.json`, `bindings.md`, `conventions.md`, `abi.md`, and `surface-0.1`
fixtures) remain unchanged.

### 0. ADR-0022 per-family single-namespace catalog model

[ADR-0022](0022-embedded-product-catalogs.md) and
[trusted local extension catalogs](../../crates/coglet-runtime/trusted-extension-catalog.md)
enforce that every trusted catalog artifact declares **exactly one**
non-reserved `namespace`, and every entry, operation, and exclusive resource in
that artifact uses that exact `<namespace>.<component>` prefix. To obey that
loader invariant without colliding with built-in `display.face` or widening
[ADR-0030](0030-softmax-app-surface.md)'s `softmax` catalog, the five new
companion families are provisioned as **five separate single-namespace local
catalog v1 artifacts** under `apps/softmax-mac/Resources/Catalogs/` with
separately reviewed `.sha256` pins (moved unchanged to `spec/catalogs/` in
December 2026):

| Catalog artifact (`Resources/Catalogs/`) | Namespace | Entries (exclusive resources) | Operations |
|---|---|---|---|
| `screen.catalog.v1.json` + `.sha256` | `screen` | `screen.perception` (none) | `screen.active_window`, `screen.capture`, `screen.document`, `screen.frame_ready`, `screen.revoked` |
| `overlay.catalog.v1.json` + `.sha256` | `overlay` | `overlay.control` (`overlay.surface`) | `overlay.state`, `overlay.point`, `overlay.highlight`, `overlay.card`, `overlay.sketch`, `overlay.figure`, `overlay.edit`, `overlay.pause`, `overlay.resume`, `overlay.clear`, `overlay.action`, `overlay.dismissed` |
| `browser.catalog.v1.json` + `.sha256` | `browser` | `browser.control` (none), `browser.sensitive` (none), `browser.history` (none), `browser.cookies` (none) | `browser.tabs`, `browser.open`, `browser.snapshot`, `browser.extract`, `browser.batch`, `browser.screenshot`, `browser.keep`, `browser.close`, `browser.commit`, `browser.downloads`, `browser.bookmarks`, `browser.history`, `browser.cookies`, `browser.navigated`, `browser.stopped` |
| `mcp.catalog.v1.json` + `.sha256` | `mcp` | `mcp.bridge` (none), `mcp.write` (none) | `mcp.catalog`, `mcp.accounts`, `mcp.call`, `mcp.write_call`, `mcp.catalog_changed` |
| `macos.catalog.v1.json` + `.sha256` | `macos` | `macos.automation` (none), `macos.step` (`macos.gui`) | `macos.apps`, `macos.script`, `macos.step`, `macos.interrupted` |

**Multi-catalog runtime provisioning:** Each artifact independently loads
through the existing `TrustedExtensionCatalog::from_pinned_bytes` verifier.
Because `RuntimeService::open_with_catalog` currently binds one
`TrustedExtensionCatalog` per WAL/service, multi-family hosting in
`apps/softmax-mac` MUST use either (a) isolated per-family adapter/helper
runtime services with dedicated WALs, or (b) an additive multi-catalog
composition extension to `coglet-runtime` (`open_with_catalogs` / repeatable
`--trusted-extension-catalog`, rejecting duplicate or colliding entries,
operations, resources and schema URIs (disjoint artifacts may share a namespace),
and recording a canonical sorted composite pin set in the WAL fence while preserving
exact single-catalog WAL compatibility). Dynamic runtime registration of new
catalogs or operations from peer advertisements remains forbidden.

### 1. Dual-provider realtime voice over `speech.session`

Implement [spec/capabilities/speech.md](../../spec/capabilities/speech.md)
`speech.session` in `apps/softmax-mac` with two allowlisted cloud
speech-to-speech routes behind the same semantic adapter boundary:

- **OpenAI Realtime API** (WebSocket speech-to-speech, ephemeral short-lived
  session token minted by the hub/auth service).
- **Google Gemini Live API** (bidirectional streaming WebSocket, ephemeral
  short-lived constrained token, optionally carrying on-demand screen frames
  over the same media transport ONLY when both `screen.perception` AND the
  explicit cloud screen-egress consent rule below are satisfied).

Key operational rules:

- **Pre-warming (`WarmEars`):** While the user is active and `speech.session` is
  enabled in Settings, the adapter MAY pre-warm the provider transport using a
  bounded idle TTL (default 120 s, configurable by policy) so push-to-talk
  key-down pays no handshake or token-minting delay. Pre-warming never opens the
  microphone before explicit PTT activation.
- **Cloud screen-egress consent:** Granting local `screen.perception` or
  enabling voice-only realtime speech NEVER implicitly authorizes transmitting
  screen frames to Google Gemini Live, OpenAI, or any other cloud provider.
  Out-of-band frame dereferencing to a cloud provider requires a separate,
  explicit user opt-in in Settings naming the destination provider, active
  `screen.perception` + provider media-egress policy grants, non-private /
  non-excluded window verification, and a visible on-screen badge whenever a
  frame is attached to a cloud turn. Frames are transmitted strictly on demand
  (single settled frame per turn/action, never continuous streaming); when cloud
  screen egress is disabled, frames remain local-only and never silently upload.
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
(`screen` catalog) covering on-demand visual and document context:

- **Strict on-demand capture (`screen.capture`):** Uses `ScreenCaptureKit` only
  upon explicit PTT capture or a granted read/action. Continuous background
  recording is forbidden.
- **Self-window exclusion & settle sampling:** Excludes all Softmax-owned
  `NSWindow`/`NSPanel` instances (Face, orb, HUD, overlays) via
  `SCContentFilter` — matching by own PID/process group, `com.softmax.`
  bundle-ID prefix (covering `com.softmax.app`, `com.softmax.app.core`, and
  bundled helpers), and Softmax's Apple Developer Team ID — and runs a bounded
  `SettleSampler` (up to 250 ms) so active scrolls or window transitions settle
  before snapping the frame.
- **No raw pixels on the CBOR wire:** Captured frames are stored in a private,
  short-lived, owner-scoped local blob cache and referenced in CBOR envelopes by
  opaque 32-hex `frame_id` and 64-hex `sha256` digest (plus closed integer
  screen/window geometry and active application bundle ID/title). Media-capable
  providers or vision capabilities dereference handles out-of-band ONLY under
  the same owner grant and explicit cloud-egress consent.
- **Whole-document reading (`screen.document`):** Separate opt-in capability
  reading the backing file of the frontmost document window (via AX document URL
  + `PDFKit` / plain-text extraction) so a coglet can inspect an entire PDF or
  file rather than only the visible viewport, bounded by strict byte/page caps
  and explicit macOS folder TCC permissions.

### 3. Zero-WebView native screen overlay (`overlay.control`)

Add the proposed `overlay.control` capability (`overlay` catalog) in
[spec/capabilities/screen-overlay.md](../../spec/capabilities/screen-overlay.md)
with exclusive resource `overlay.surface` (avoiding any collision with built-in
`display.face`):

- **Transparent non-activating overlay panels:** Full-display `NSPanel` windows
  at `.screenSaver` level with `.canJoinAllSpaces` that never steal keyboard
  focus and are excluded from `ScreenCaptureKit`.
- **Two zero-WebView native renderers with strict process isolation:**
  - **S3a — Native declarative primitives (in-process Swift, zero JS):**
    Pointers (`overlay.point`), region highlights (`overlay.highlight`), pinned
    cards (`overlay.card`), and declarative 2D marks (`overlay.sketch` with
    `format: "marks_v1"`) are closed-schema data structures rendered directly
    via **Core Text** and **Core Animation (`CALayer`)**.
  - **S3b — Procedural 2D scripts & 3D geometry worker (out-of-process helper
    `Contents/Helpers/SoftmaxOverlayWorker`):** Because public macOS
    `JavaScriptCore` provides no in-process API to enforce hard heap ceilings or
    preemptively kill runaway scripts without risking host-process termination,
    all `JSC` execution (`overlay.sketch` `script_v1` and `overlay.figure`
    procedural 3D mesh builders) runs inside a dedicated, unprivileged helper
    process (`SoftmaxOverlayWorker`) with zero network, zero filesystem, and
    zero TCC entitlements, communicating with `Softmax.app` over a `0600` Unix
    domain socket. `Softmax.app` enforces hard OS wall-clock watchdogs
    (`50 ms` 2D / `500 ms` 3D) and RSS/memory-footprint limits via `SIGKILL` +
    clean worker respawn, returning `deadline_exceeded` or `resource_exhausted`
    without ever destabilizing the UI. The 3D worker accepts only closed typed
    geometry parameters (never free-form `recipe_json` blobs), enforces
    **120,000 vertices per part** and **32 parts per scene**, and streams typed
    vertex/normal/UV/index buffers to the native **Apple Metal** stage in
    `Softmax.app`.
- **Speech pacing, scroll-following & barge-in:** Drawing beats pace against
  `speech.position` milestones, follow scrolling windows via `AXUIElement`
  observation where available, pause cleanly on `speech.barge_in`, and support
  live part-ID edits (`recolor`, `move`, `scale`, `erase`, `undo`) using closed
  typed parameter lists (no open `ProfileMap`) and immediate `Escape` dismissal.
- **Float-free wire coordinates:** All wire coordinates use closed integer
  points or milli-normalized display units (`0..10000` for positions,
  `1..10000` for extents, clamped/rejected on display overflow) to obey
  [common conventions](../../spec/conventions.md#encoding).

### 4. Signed-in Chromium browser adapter (`browser.control` / `browser.sensitive` / `browser.history` / `browser.cookies`)

Add the proposed browser capability (`browser` catalog) in
[spec/capabilities/browser-mcp-macos.md](../../spec/capabilities/browser-mcp-macos.md):

- **Native Messaging architecture over authenticated UDS:** A signed Chromium
  extension (Chrome, Arc, Brave, Edge, Vivaldi) paired with a bundled native
  messaging helper (`Contents/Helpers/SoftmaxBrowserHost`). Each browser's
  Native Messaging manifest pins ONLY that browser's exact store extension ID in
  `allowed_origins` (no wildcards, no dev IDs in release builds).
  `SoftmaxBrowserHost` connects to `Softmax.app` / `cogletd` strictly over a
  private `0600` Unix domain socket inside `0700`
  `~/Library/Application Support/Softmax/run/` (never a `127.0.0.1` TCP port),
  authenticated by peer UID (`LOCAL_PEERCRED`), code-signing Team ID / audit
  token (`SecCodeCopyGuestWithAttributes`), and a per-session 256-bit random
  bearer token.
- **Task tab groups:** Agents act in background tabs inside a named task tab
  group beside the user's tab (or join the active tab when explicitly requested),
  auto-closing scratch tabs at turn end while keeping `result` or `waiting`
  tabs.
- **Low-round-trip verbs without arbitrary JS eval:** Exposes ref-based
  accessibility/DOM snapshots (`browser.snapshot`), host-implemented text/table/
  link extraction (`browser.extract`), batched UI operations up to 20 steps
  (`browser.batch`), and coordinate fallback (`browser.screenshot` + coordinate
  actions) for canvas surfaces. Arbitrary guest-supplied JS evaluation
  (`browser.eval`) is **disallowed** under `browser.control` because a
  `read_only: true` flag cannot be enforced against arbitrary page scripts and
  would bypass `browser.sensitive`.
- **Host-enforced safety boundary:**
  - Separates read/navigation (`browser.control`) from irreversible actions
    (`browser.sensitive` → `browser.commit`: submit, post, send, purchase,
    delete, dialog-accept, file-upload, file-download, bookmark-create,
    cookie-delete).
  - `browser.batch` enforces host/extension-side checks on every step (including
    `elementsFromPoint` hit-testing for `click_at`/`drag_at`, focused-element
    checks for `press_key`, and cross-origin iframe refusal), refusing any
    password/OTP/passkey field, form submit, file input, or sensitive target
    with `permission_denied`.
  - `browser.commit` ALWAYS enforces host-side person confirmation via a native
    confirmation card; guest arguments carry **no** `"preapproved"` or consent-
    waiver field.
  - Enforces per-origin allow/deny rules, never reads passwords/2FA codes
    (pausing with `waiting` for the user to type them), and binds the extension's
    toolbar Stop button directly to the adapter `Kill` off-switch.

### 5. Generic MCP / Composio SaaS adapter (`mcp.bridge` / `mcp.write`)

Formalize the MCP and Composio bridge proposed in
[Secrets and adapters](../cogent-design/secrets.md#the-mcp-adapter) (`mcp`
catalog) in [spec/capabilities/browser-mcp-macos.md](../../spec/capabilities/browser-mcp-macos.md):

- **Dual backend over UDS, one closed adapter surface:** Wraps both managed
  Composio OAuth toolkits (Gmail, Calendar, Google Docs, Linear, Jira, Slack,
  HubSpot, etc.) and user-allowlisted local stdio MCP servers behind a single
  helper process (`Contents/Helpers/SoftmaxMCPHost`) communicating over a
  private `0600` Unix domain socket with peer UID / Team ID + per-session bearer
  token authentication (never an unauthenticated `127.0.0.1` TCP listener).
- **Closed pinned catalog + host-classified tool manifest:** The ADR-0022 `mcp`
  catalog fixes the exact five Coglet operations (`mcp.catalog`, `mcp.accounts`,
  `mcp.call`, `mcp.write_call`, `mcp.catalog_changed`); dynamic MCP server
  discovery never mutates Coglet catalogs or registers new Coglet operations.
  `SoftmaxMCPHost` enforces a host-owned, `schema_sha256`-pinned per-server tool
  manifest classifying each tool as `"read"` or `"write"`. Server self-declared
  hints (such as `readOnlyHint`) MUST NOT be trusted. Any unknown or
  schema-changed tool fails closed (`permission_denied`) until reviewed.
- **Vault-only credentials, closed args & scrubbing:** OAuth tokens and API keys
  stay in the adapter/vault and are scrubbed from every tool outcome before
  event emission. Tool inputs/outputs travel as bounded JSON text
  (`args_json`/`result_json`, never open CBOR `ProfileMap`), validated by
  `SoftmaxMCPHost` against the tool's pinned JSON Schema before dispatch.
- **Strict two-tier approval (no `"kernel"` approval):**
  - Host-classified read/local-draft tools belong to `mcp.bridge`
    (`approval: "none"` once `mcp.bridge` is granted).
  - External/irreversible mutations belong to `mcp.write` and unconditionally
    require `approval: "person"` (a native Softmax confirmation card showing
    server, account, tool, `summary`, and scrubbed argument preview). Undefined
    `"kernel"` approval and policy-waiver shortcuts are disallowed. Multi-account
    disambiguation is always explicit.

### 6. Supervised macOS GUI fallback (`macos.automation` / `macos.step`) and helper-process runtime isolation

S5b implementation deferral: the Shortcuts wire arm is retained but currently
returns `permission_denied`, even for previously allowlisted names. Exact-name
trust cannot enforce the unconditional self-target and System Events exclusions:
a workflow can change after enrollment or delegate effects to other actions.
The enrollment UI is disabled. Follow-up support requires immutable workflows
and reviewed effects/targets; there is no trusted-Shortcut exception. Reviewed,
digest-pinned AppleScript templates and supervised GUI steps remain available.

1. **Action hierarchy for unadapted Mac apps**
   (`macos` catalog in
   [spec/capabilities/browser-mcp-macos.md](../../spec/capabilities/browser-mcp-macos.md)):
   - First: native structured Coglet adapter or MCP/Browser adapter.
   - Second: allowlist-only app scripting (`macos.script`: explicitly
     user-allowlisted Shortcuts by exact name, or host-reviewed parameterized
     AppleScript templates targeting allowlisted bundle IDs — never arbitrary
     guest-authored AppleScript text and never relying on bypassable pattern
     blacklisting).
   - Last resort: single-step supervised GUI action (`macos.step`, exclusive
     resource `macos.gui`, separate high-privilege catalog entry analogous to
     `softmax.app_sensitive` in [ADR-0030](0030-softmax-app-surface.md))
     requiring explicit per-step user confirmation on a native consent card
     (no multi-step session waiver) and aborting immediately on global `Escape`.
   - Self-target exclusion rejects Softmax's own PID/process group, any
     `com.softmax.` bundle-ID prefix, and any binary signed with Softmax's Apple
     Developer Team ID + Softmax signing identifier.
   - Blind `System Events` / `cliclick` UI scripting is forbidden.
2. **Helper-process isolation (`Contents/Helpers/`):**
   - Migrate `apps/softmax-mac` from in-process WAMR execution to a bundled
     `Contents/Helpers/cogletd` helper process over a private `0600` Unix domain
     socket (matching the existing `HubTransport` helper pattern), alongside
     `SoftmaxOverlayWorker`, `SoftmaxBrowserHost`, and `SoftmaxMCPHost`.
   - A guest or C-level runtime fault, OOM, or `SIGSEGV` in `cogletd` or any
     worker/bridge helper can no longer terminate `Softmax.app`; the app
     observes socket loss, cancels active audio/overlay output, and offers clean
     Restart recovery.
3. **Embedded → `cogletd` WAL, catalog pin-fence & contract-profile migration:**
   - [ADR-0022](0022-embedded-product-catalogs.md) and
     [trusted local extension catalogs](../../crates/coglet-runtime/trusted-extension-catalog.md)
     fence every WAL to its exact `(catalog pin(s), contract_profile)` pair;
     reopening an embedded WAL under a changed catalog set or profile MUST fail
     closed and MUST NOT rewrite or reinterpret historical receipts.
   - Therefore, the S5 cutover from in-process WAMR to `Contents/Helpers/cogletd`
     performs a clean WAL cutover: (1) `Softmax.app` drains or cancels any
     pending in-flight embedded extension actions, closes every live embedded
     adapter link, and cleanly stops the embedded `RuntimeService`, preserving
     the existing embedded WAL untouched as a read-only audit archive
     (`~/Library/Application Support/Softmax/wal-embedded-archive/`); unacknowledged
     embedded extension receipts are never replayed across the WAL boundary;
     (2) `Contents/Helpers/cogletd` becomes the **sole WAL owner/writer** and
     opens a **new, explicitly selected WAL path** provisioned with its reviewed
     `--contract-profile` (`surface-0.2` or `surface-0.1`) and pinned
     `--trusted-extension-catalog` artifact(s), preserving that exact
     `(catalog pin(s), contract_profile)` pair on every subsequent reopen
     (`Softmax.app` speaks only over the `0600` UDS and never opens the
     `cogletd` WAL directly); (3) user-level Settings, paired hub identity, and
     consent preferences live outside the WAL and carry forward unchanged.
     Rolling back to an earlier embedded build never mutates or reopens the
     `cogletd` WAL.

### Explicit non-goals & preserved boundaries

- **No unsandboxed shell/JS agent harness:** Coglets remain Wasm-sandboxed
  policies running under WAMR/Wasmtime with deterministic journals and replay.
  Only OS-edge I/O adapters run natively in Swift/Rust helpers, and procedural
  overlay JS runs strictly inside the unprivileged `SoftmaxOverlayWorker`
  helper process.
- **No Accessibility scraping of Softmax's own UI:** Self-observation and
  control of `Softmax.app` — matched by own PID/process group, `com.softmax.`
  bundle-ID prefix (covering `com.softmax.app`, `com.softmax.app.core`, and
  bundled helpers), and Softmax's Apple Developer Team ID — remain exclusively
  under [ADR-0030](0030-softmax-app-surface.md)'s closed semantic control tree.
- **No fabricated state or silent cloud switches:** Unwired features are not
  presented as active; missing permissions, disabled cloud screen egress, or
  offline hubs fail honestly.
- **No wire break to `spec-v0`:** All new operations use valid two-component
  `capability-name` identifiers inside per-family ADR-0022 product extension
  catalogs and keep `surface-0.1` and `surface-0.2` peers unaffected.

## Alternatives

- **Embed an unsandboxed Bun/Node agent runtime in `Softmax.app`:** Fast to
  prototype, but discards Wasm isolation, deterministic replay, per-operation
  capability grants, and safe policy patching by `Factory`/`Optimizer`.
- **Place all companion capabilities inside ADR-0030's single `softmax` catalog
  (or under `display.overlay`):** Violates the ADR-0022 single-namespace rule
  for `screen`/`overlay`/`browser`/`mcp`/`macos`, collides with built-in
  `display.face`, and couples unrelated helper lifecycles and pin reviews into
  one monolithic catalog. Separate per-family catalogs keep each surface
  independently reviewable and pin-isolated.
- **Run untrusted overlay `JavaScriptCore` in-process inside `Softmax.app`:**
  Public macOS `JavaScriptCore` lacks hard heap-cap and preemptive loop-kill
  APIs, so a runaway or pathological script could OOM or hang the Mac UI.
  Isolating `JSC` inside `SoftmaxOverlayWorker` gives OS-enforced `SIGKILL`
  watchdogs and memory limits while keeping `com.apple.security.cs.allow-jit`
  off the main `Softmax.app` binary.
- **Render 2D/3D screen overlays inside `WKWebView`:** Simpler initial JS glue,
  but adds multi-hundred-megabyte WebContent processes, noticeable first-paint
  latency on overlay summon, focus/transparency quirks across Spaces, and a
  broader attack surface than native Core Animation/Metal + isolated worker.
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
- **Security & privacy:** Adds Screen Recording (`ScreenCaptureKit`), explicit
  separate opt-in for cloud screen-frame egress (e.g., Gemini Live), optional
  Desktop/Documents/Downloads access (only for `screen.document`), optional
  Automation/Accessibility (only for `macos.script`/`macos.step` and overlay
  scroll-following), and Chrome Native Messaging (explicit extension install
  with per-browser pinned extension IDs over `0600` UDS). Each permission is
  requested only on explicit user opt-in for that capability, never bundled as a
  mandatory first-run gate. (ADR-0056 changes this for pairing with the browser
  extension only: installing the extension is the opt-in.)
- **Operations:** Bundling `cogletd`, `SoftmaxOverlayWorker`,
  `SoftmaxBrowserHost`, and `SoftmaxMCPHost` requires nested Developer ID code
  signing (helpers signed before outer app, with `allow-jit` restricted strictly
  to `SoftmaxOverlayWorker`) and notarization checks in
  `apps/softmax-mac/scripts/release.py`.

## Verification

This ADR defines the design and normative capability contracts; wire-shape and
catalog-loading conformance is verified by the companion schema/catalog suite,
while native macOS adapter execution and real-Mac behavior remain separately
gated per vertical slice in
[Softmax Mac companion architecture](../design/softmax-mac-companion-architecture.md#4-vertical-slice-roadmap-and-acceptance-gates):

- **Docs & link integrity (this PR):** `python3 scripts/check-assets.py`, offline
  `lychee --offline --include-fragments './**/*.md'` (and relative-link check)
  pass with zero broken links/anchors; `python3 docs/cogent-design/render.py`
  outputs match committed HTML with zero diff.
- **Closed schemas, digest-pinned catalogs, golden fixtures & conformance
  harness (companion catalogs PR #286, required before slice qualification):**
  - **Closed CDDL & JSON Schema 2020-12 definitions:**
    `spec/messages/screen.{cddl,schema.json}`,
    `spec/messages/overlay.{cddl,schema.json}`,
    `spec/messages/browser.{cddl,schema.json}`,
    `spec/messages/mcp.{cddl,schema.json}`, and
    `spec/messages/macos.{cddl,schema.json}` (float-free, binary-free, closed
    records, explicit ID grammars, bounded `0..10000` milli coordinates, no open
    maps).
  - **ADR-0022 single-namespace catalogs & separately reviewed pins:**
    `apps/softmax-mac/Resources/Catalogs/{screen,overlay,browser,mcp,macos}.catalog.v1.json`
    and `.sha256`, generated and drift-checked by
    `python3 spec/tests/build_companion.py --check` and `codegen/run --check`.
  - **Golden positive & negative fixtures:**
    `spec/fixtures/{screen,overlay,browser,mcp,macos}/cases.json` (golden
    positives with canonical `cbor_hex` plus closed negatives covering floats
    including integer-valued floats on milli coordinates, unknown/missing
    fields, generic-envelope bypass attempts, out-of-range `0..10000` milli
    coordinates, `browser.batch` 21-step refusal, oversize strings/arrays,
    unknown enums, and forbidden raw pixel/secret fields).
  - **Python & Rust conformance suites:**
    - `python3 -m unittest spec/tests/test_companion.py` (verifies single-namespace
      catalog invariants and out-of-namespace rejection, exclusive resources
      `overlay.surface` and `macos.gui`, cross-agreement across CDDL oracle,
      JSON Schema 2020-12, and generated codecs, plus wire-level float,
      generic-envelope bypass, and major-type-2 byte-string rejection).
    - `cargo test --test integration -p coglet-runtime ` -- companion_catalogs::
      (`crates/coglet-runtime/tests/integration/companion_catalogs.rs`: loads all five
      catalogs through `TrustedExtensionCatalog::from_pinned_bytes` with their
      reviewed pins, rejects wrong pins, 1-byte mutations, and out-of-namespace
      entries/operations/resources, and fails closed in the embedded IR on
      floats, CBOR byte strings, unknown fields, and out-of-range milli values).
  - **Catalog tightening required prior to S3b/S4/S5 qualification:** PR #286's
    initial v1 catalogs were generated from draft 1 of this ADR and MUST be
    updated (with freshly reviewed `.sha256` pins and matching fixture updates)
    before S3b/S4/S5 native qualification to: (1) remove arbitrary-JS
    `browser.eval` from `browser.control`, (2) remove `confirm_mode: "preapproved"`
    from `browser.commit`, (3) remove `"kernel"` from `mcp-tool-info.approval`,
    (4) replace `overlay-figure-part.recipe_json` with closed typed geometry
    parameters, and (5) replace free-form `macos-script.script` with allowlisted
    `template_id` references.
- **Native & real-Mac vertical-slice gates (separate from schema conformance):**
  - **S1 (Realtime voice):** `SpeechSessionProviderTests` (OpenAI + Gemini Live
    normalization, `WarmEars` TTL without mic open, cloud screen-egress opt-in
    enforcement, barge-in truncation, offline fallback to local STT/TTS) +
    real-Mac acoustic/latency proof.
  - **S2 (Screen perception):** `ScreenCaptureExclusionTests` (self-window
    filter, `SettleSampler`, private handle redaction, no raw pixels on CBOR
    wire, `screen.document` bounds, cloud-egress refusal when opt-in is off).
  - **S3 (Native overlay):** `OverlaySandboxTests` (S3a native zero-JS
    primitives; S3b `SoftmaxOverlayWorker` `0600` UDS isolation, `SIGKILL`
    watchdog returning `deadline_exceeded` / `resource_exhausted` without UI
    crash, 120k vertex cap, float-free `0..10000` milli-coords with overflow
    clamping/rejection, `SpeechPosition` pacing, `Escape` kill switch, Reduce
    Motion fallback).
  - **S4 (Browser & MCP):** `BrowserBridgeProtocolTests` (`0600` UDS + `0600`
    `browser.token` + peer Team ID/token auth, per-browser pinned
    `allowed_origins`, tab-group isolation, `browser.tabs` owned-tab default,
    batch ≤20 + 21-step refusal, stale `nav_seq` → `conflict`, host-side refusal
    of password/submit/sensitive/cross-origin-iframe steps, mandatory
    host-enforced `browser.commit` consent with no guest waiver, toolbar
    `Kill`); `MCPAdapterTests` (`0600` UDS + peer auth, closed
    `schema_sha256`-pinned host tool manifest refusing self-declared server read
    hints and unknown tools, secret scrubbing, mandatory `"person"` confirmation
    on `mcp.write_call`).
  - **S5 (Helper isolation, `macos.step` & WAL cutover):**
    `HelperCrashRecoveryTests` (`SIGKILL` on `cogletd` leaves `Softmax.app`
    alive, stops audio/overlays, recovers on Restart; WAL cutover preserves
    embedded WAL archive untouched and enforces `(catalog pin, contract_profile)`
    fence on fresh `cogletd` WAL), `MacOSStepConsentTests` (strict per-step
    consent with no session waiver, Team ID + `com.softmax.` prefix + PID
    self-target refusal, allowlist-only `macos.script`, `Escape` abort, nested
    helper signing verification with `allow-jit` limited to
    `SoftmaxOverlayWorker`).

## Approval

Pending independent review and the accepting PR.

# Screen perception and native overlay capabilities (proposed)

> **Names on this page.** The prose says *adapter* and *router* ([ADR-0020](../../docs/adr/0020-vocabulary.md)). Identifiers, file names and wire names still say `surface` and `hub` until the rename lands; they mean the same things. The runtime's own dispatcher is called the *event router*.

Decision: [ADR-0049](../../docs/adr/0049-softmax-mac-companion-adapters.md).
Imports [common conventions](../conventions.md) and [adapter protocol](../surface-protocol.md).
`MUST`, `MUST NOT`, and `SHOULD` have their RFC 2119 meanings.
These capabilities are provisioned through two separate single-namespace
[ADR-0022](../../docs/adr/0022-embedded-product-catalogs.md) trusted product
extension catalogs under `apps/softmax-mac/Resources/Catalogs/`:
`screen.catalog.v1.json` (namespace `screen`) and `overlay.catalog.v1.json`
(namespace `overlay`), with closed CDDL/JSON schemas in
`spec/messages/{screen,overlay}.{cddl,schema.json}` and golden fixtures in
`spec/fixtures/{screen,overlay}/cases.json`. The frozen `spec-v0` catalog
(`bindings.json`) is unchanged. Every entry, operation, and resource uses its
catalog's single-namespace `<namespace>.<component>` prefix, and all wire
records obey the float-free, binary-free core deterministic CBOR profile with
closed records and bounded lengths.

---

## 1. Screen perception (`screen.perception`)

### Discovery and privacy contract

The `screen.perception` catalog entry (in `screen.catalog.v1.json`) advertises
read `screen.active_window`, actions `screen.capture` and `screen.document`, and
events `screen.frame_ready` and `screen.revoked`. It has no exclusive output
resource; multiple coglets may hold read-only grants subject to owner privacy
policy.

- **Strict on-demand capture:** The adapter MUST NOT continuously record, poll,
  or buffer display pixels in the background. Capture occurs ONLY in response to
  an admitted `screen.capture` action or an explicit user-triggered capture
  hook (such as push-to-talk key-down when screen context is enabled in
  Settings).
- **No raw pixels on the CBOR wire:** Image bytes MUST NOT be embedded in CBOR
  envelopes (major type 2 is forbidden, and base64-encoded image payloads are
  forbidden). The adapter stores each captured image in a private, owner-scoped,
  memory-first or `0600` ephemeral local blob store (`PrivateFrameStore`,
  default TTL 300 s, hard cap 16 live frames per session), binding each
  `frame_id` at capture time to `(owner_coglet_id, grant_epoch,
  provider_egress_epoch, sha256)`, and returns only the opaque 32-hex `frame_id`
  plus its 64-hex `sha256` digest. Any out-of-band vision/LLM gateway or
  realtime media transport calling `dereference(frame_id, owner, grant_epoch)`
  MUST present the active authenticated owner identity and current runtime
  `grant_epoch`; `PrivateFrameStore` compares both against the frame's bound
  metadata, re-verifies `sha256`, and rejects any owner mismatch, stale grant
  epoch, or expired handle with `permission_denied`.
- **Explicit cloud media-egress consent:** Granting local `screen.perception`
  (or macOS Screen Recording TCC) NEVER implicitly authorizes uploading captured
  frames to Google Gemini Live, OpenAI, or any other cloud provider. A media
  transport MAY dereference and transmit a captured frame to a cloud provider
  ONLY when all of the following hold:
  1. The user has enabled a separate, explicit **Cloud screen sharing** opt-in
     in Settings naming the destination provider (distinct from voice-only
     realtime audio).
  2. Both `screen.perception` and the provider's cloud media-egress grant are
     active in the current grant epoch, verified on dereference against the
     frame's bound `(owner_coglet_id, grant_epoch, provider_egress_epoch)`.
  3. The source window is NOT `private_window=true` and NOT on the user's
     excluded-app / excluded-origin list.
  4. A visible on-screen indicator (menu-bar / TalkHUD badge) shows that a
     screen frame is attached to the cloud turn, and transmission is strictly
     on demand (single settled frame per user turn or admitted action — never
     continuous video streaming).
  When cloud screen egress is disabled or unavailable, frames remain strictly
  local (or the turn runs audio-only with an explicit status indicator; the
  adapter MUST NOT silently upload pixels). Revoking `screen.perception`,
  revoking macOS Screen Recording TCC, or toggling off **Cloud screen sharing**
  MUST immediately invalidate all cached frame handles, cancel any in-flight
  cloud provider frame uploads, and emit `screen.revoked`.
- **Self-window exclusion:** On macOS (`ScreenCaptureKit`), the adapter MUST
  exclude every Softmax-owned `NSWindow` and `NSPanel` (Face, orb, PTT HUD,
  menu extra, overlay panels, consent cards) via `SCContentFilter` — matching by
  own PID/process group, `com.softmax.` bundle-ID prefix (covering
  `com.softmax.app`, `com.softmax.app.core`, and all bundled helpers), and
  Softmax's Apple Developer Team ID signing identity — so Softmax UI never leaks
  into captured frames.
- **Settle sampling:** Before committing a frame, the adapter SHOULD run a
  bounded `SettleSampler` (default wait window `0..250 ms`, configurable per
  request via `settle_ms`) comparing consecutive display hashes so active window
  animations or scrolls finish before capture. Expiry of `settle_ms` captures
  the latest frame without failing.
- **Private owner-unicast events:** `screen.frame_ready` and `screen.revoked`
  are owner-unicast observations per [ADR-0038](../../docs/adr/0038-private-observation-ownership.md);
  delegation or wildcard subscription MUST NOT widen their audience.

### Closed wire types and integer coordinate convention

To preserve float-free deterministic CBOR across Retina/non-Retina and
multi-display layouts, all identifiers, rectangles, and points use closed
bounded types:

```idl
DisplayId    = u64                    # 0..18446744073709551615
FrameId      = str                    # ^[0-9a-f]{32}$ (128-bit lowercase hex)
Sha256Hex    = str                    # ^[0-9a-f]{64}$ (256-bit lowercase hex)
OverlayId    = str(1..64)             # UTF-8 bytes
StreamId     = str                    # ^[0-9a-f]{32}$ (matches speech stream id)
SayIndex     = u16                    # 0..65535
MilliPos     = 0..10000               # 0.0000..1.0000 normalized display position
MilliExtent  = 1..10000               # 0.0001..1.0000 normalized display extent

RectPx
  display_id  DisplayId
  x           -2147483648..2147483647 # Logical points in global display coordinates
  y           -2147483648..2147483647
  width       1..32768
  height      1..32768
  scale_milli 1000..4000              # Backing scale factor * 1000 (e.g. 2000 for 2x Retina)

RectMilli
  x           MilliPos                # 0..10000
  y           MilliPos                # 0..10000
  w           MilliExtent             # 1..10000 (renderer clamps x + w to 10000)
  h           MilliExtent             # 1..10000 (renderer clamps y + h to 10000)
```

Normalized coordinates inside a display or window ALWAYS use integer
**milli-units** (`0..10000` for positions, `1..10000` for extents), never
IEEE-754 floats (including integer-valued floats such as `5000.0`). Every record
is closed (unknown fields fail validation).

### Reads, actions, and events

| Operation | Direction | Args / Payload | Semantics & bounds |
|---|---|---|---|
| `screen.active_window` | read | `{}` → `{display_id: DisplayId, app_bundle_id: str(0..256), app_name: str(0..256), window_title: str(0..256), bounds: RectPx, has_document_url: bool, private_window: bool}` | Metadata only; no pixels. Password-manager/private-browsing windows set `private_window=true` and redact `window_title` to `""`. |
| `screen.capture` | action | `{scope: "active_display" \| "active_window" \| "cursor_display", settle_ms: 0..250, max_edge_px: 512..2560}` | Captures one frame on demand. Fails `permission_denied` if macOS Screen Recording is not granted or if the target window is marked `private_window=true` by policy. Outcome result: `{frame_id: FrameId, sha256: Sha256Hex, mime: "image/jpeg" \| "image/png", width_px: 1..2560, height_px: 1..2560, bounds: RectPx, app_bundle_id: str(0..256), window_title: str(0..256), expires_ms: 0..300000}`. |
| `screen.document` | action | `{max_bytes: 1024..65536, max_pages: 1..32}` | Separate grant required. Resolves the frontmost window's backing document URL (via Accessibility `AXDocument` or app metadata) and extracts UTF-8 text (e.g. `PDFKit` for PDFs, bounded UTF-8 read for text/markdown/spreadsheets). Never walks Desktop/Documents/Downloads unsolicited. Fails `permission_denied` if folder TCC or grant is absent, `not_found` if frontmost window has no backing file. Outcome result: `{doc_sha256: Sha256Hex, mime: str(1..128), title: str(0..256), page_count: 0..1000000, truncated: bool, text: str(0..65536)}`. |
| `screen.frame_ready` | event | `{frame_id: FrameId, sha256: Sha256Hex, trigger: "ptt" \| "action", bounds: RectPx, app_bundle_id: str(0..256), expires_ms: 0..300000}` | Emitted when a PTT-coupled or admitted capture completes. |
| `screen.revoked` | event | `{reason: "tcc_revoked" \| "policy_disabled" \| "session_closed"}` | Emitted when Screen Recording permission, Cloud screen sharing, or user toggle is revoked; adapter immediately purges cached frames and cancels any in-flight cloud provider frame uploads. |

### Limits and replay

- `screen.capture` rate limit: at most 4 admitted captures per 10 seconds per
  coglet; overflow fails `resource_exhausted`.
- Replay reads recorded metadata and `sha256`/`frame_id` from the step journal
  and never re-invokes `ScreenCaptureKit` or reads local files.

---

## 2. Native screen overlay (`overlay.control`)

### Discovery and exclusive resource

The `overlay.control` catalog entry (in `overlay.catalog.v1.json`, namespace
`overlay`) advertises read `overlay.state`, actions `overlay.point`,
`overlay.highlight`, `overlay.card`, `overlay.sketch`, `overlay.figure`,
`overlay.edit`, `overlay.pause`, `overlay.resume`, and `overlay.clear`, and
events `overlay.action` and `overlay.dismissed`.

- **Exclusive resource:** `overlay.surface` (required on all nine `overlay.*`
  actions; NOT required on read `overlay.state` or events `overlay.action` /
  `overlay.dismissed`). Using the `overlay` namespace avoids any collision with
  built-in `display.face` while obeying the ADR-0022 single-namespace rule. Only
  one coglet (typically Face) may hold `overlay.surface` at a time so pointers,
  annotations, and 3D figures never collide across coglets.
- **Window mechanics (macOS):** Transparent, non-activating `NSPanel` per active
  display at `.screenSaver` level with `.canJoinAllSpaces`, click-through by
  default except on interactive card buttons/drag handles and 3D orbit targets.
  Every overlay panel MUST be registered with the `screen.perception` exclusion
  filter.
- **Instant user override:** Global `Escape` (or the menu-bar Dismiss Overlay
  command) immediately clears all overlay surfaces on the host without waiting
  for a coglet step, cancels pending overlay actions with `cancelled` outcomes,
  and emits `overlay.dismissed {reason: "user_escape"}`.
- **Accessibility & Reduce Motion:** When macOS Reduce Motion is enabled,
  cursor flight, spring physics, and stroke-reveal animations collapse to instant
  final placement with clear high-contrast outlines.

### Zero-WebView native rendering and helper-process isolation

To avoid `WKWebView` memory, focus, and process overhead while keeping the
`Softmax.app` UI safe from untrusted script or geometry faults, `apps/softmax-mac`
splits overlay execution across two strict trust tiers:

1. **S3a — Native declarative primitives (in-process Swift, zero JS):**
   - `overlay.point`, `overlay.highlight`, `overlay.card`, and declarative
     `overlay.sketch` (`format: "marks_v1"`) are closed-schema data structures
     validated directly in Swift and rendered via **Core Text** and **Core
     Animation (`CALayer`)**.
   - Runs zero JavaScript inside `Softmax.app`; no JIT entitlement is required on
     the main UI binary.
2. **S3b — Procedural 2D scripts (`script_v1`) & 3D geometry builder (`overlay.figure`) in `Contents/Helpers/SoftmaxOverlayWorker`:**
   - Public macOS `JavaScriptCore` (`JSContext`/`JSVirtualMachine`) does NOT
     provide public APIs to enforce a hard heap byte limit or preemptively kill
     an infinite JS loop in-process without risking host-process termination.
     Therefore, all `JSC` execution — both `overlay.sketch` (`format: "script_v1"`)
     and the procedural 3D geometry generator for `overlay.figure` — MUST run
     inside a dedicated, unprivileged **helper process**
     (`Contents/Helpers/SoftmaxOverlayWorker`), NEVER in-process inside
     `Softmax.app`.
   - `SoftmaxOverlayWorker` runs with **no network access, no filesystem
     handles, and no TCC entitlements**, communicating with `Softmax.app` over
     a private `0600` Unix domain socket authenticated via peer UID / Team ID
     and per-session bearer token. `com.apple.security.cs.allow-jit` is granted
     ONLY to `SoftmaxOverlayWorker`, never to `Softmax.app`.
   - **2D procedural sketch (`script_v1`):** Runs the pinned 2D drawing runtime
     inside `SoftmaxOverlayWorker` with only a minimal deterministic `__host`
     surface (monotonic clock, text metrics, render-command drain), returning a
     bounded list of validated draw commands (≤2,048 marks per canvas) with
     stable sequential part IDs (`p1`, `p2`, …) and mark IDs (`m0`, `m1`, …)
     that `Softmax.app` renders natively into `CALayer` strokes.
   - **3D procedural geometry (`overlay.figure`):** Runs the tree-shaken
     procedural geometry builder inside `SoftmaxOverlayWorker` from closed typed
     `OverlayFigurePart` specifications (never arbitrary JSON blobs or raw code
     strings), generating typed `positions`, `normals`, `uvs`, and `indices`
     buffers capped at **120,000 vertices per part** and **32 parts per scene**.
     `Softmax.app` validates header counts and buffer lengths before uploading
     to a native **Metal** stage (`MTKView` / `CAMetalLayer`) inside a floating
     interactive card.
   - **OS-enforced watchdog & memory ceilings:** `Softmax.app` supervises
     `SoftmaxOverlayWorker` with a hard wall-clock watchdog (`50 ms` per 2D
     sketch/edit call; `500 ms` per 3D figure build) and OS memory-footprint
     monitoring (`proc_pid_rusage` / Mach task footprint ceiling: `64 MB` RSS
     for 2D builds, `256 MB` RSS for 3D geometry builds). Any watchdog expiry,
     memory-ceiling breach, or worker crash immediately `SIGKILL`s and respawns
     `SoftmaxOverlayWorker`, returns `deadline_exceeded` or `resource_exhausted`
     (per [shared errors](../conventions.md#shared-errors)), and leaves
     `Softmax.app` and existing rendered layers unaffected.

### Speech pacing and scroll-following

- **Speech pacing (`pace_stream`):** Any `overlay.point`, `overlay.highlight`,
  `overlay.sketch`, or `overlay.figure` action MAY supply an optional
  `pace_stream: StreamId` (matching an active `speech.control` / `speech.session`
  stream ID) and optional `say_index: SayIndex`. The adapter releases
  strokes/moves in lockstep with native `speech.position` playback progress. On
  `speech.barge_in`, the adapter immediately pauses drawing at the current
  stroke boundary (without wiping already-drawn marks) until `overlay.resume`,
  `overlay.edit`, or `overlay.clear` arrives.
- **Scroll-following (`anchor_window`):** When an annotation targets a specific
  window (`anchor_window: str(1..256)`) and macOS Accessibility is granted, the
  adapter attaches a lightweight scroll watcher that translates anchored marks
  by the window's scroll delta and hides marks when the target window closes or
  moves behind another space.

### Closed overlay parameter and figure types

```idl
OverlayTone       = "ink" | "mint" | "amber" | "coral" | "sky" | "violet" | "grey"
OverlayParamValue = null | bool | -2147483648..2147483647 | str(0..256)
OverlayParam      = {name: str(1..32), value: OverlayParamValue}
FigureKind        = "box" | "sphere" | "cylinder" | "cone" | "torus"
                  | "extrude" | "lathe" | "tube" | "grid" | "axes" | "label"
OverlayFigurePart = {part_id: OverlayId, kind: FigureKind, params: [0*32 OverlayParam]}
```

Open maps (`ProfileMap`) and free-form embedded JSON blobs (`recipe_json`) are
disallowed on the wire. The single bounded text payload `overlay.sketch.source`
(`str(1..32768)`) is strictly adapter-interpreted drawing data (`marks_v1` in
S3a; pure-2D draw commands inside zero-network/zero-FS/zero-TCC
`SoftmaxOverlayWorker` in S3b) that can never register or invoke Coglet
operations or perform I/O; during deterministic replay, the runtime replays the
journaled `source` and returned `part_ids` outcome without re-executing
`SoftmaxOverlayWorker`.

### Operations

| Operation | Direction | Args / Payload | Semantics & bounds |
|---|---|---|---|
| `overlay.state` | read | `{}` → `{visible: bool, paused: bool, display_ids: [0*16 DisplayId], items: [0*64 {id: OverlayId, kind: "point" \| "highlight" \| "card" \| "sketch" \| "figure", display_id: DisplayId, bounds: RectPx, part_count: 0..2048}]}` | Returns up to 64 live overlay items. No exclusive resource required. |
| `overlay.point` | action | `{id: OverlayId, display_id: DisplayId, x_milli: MilliPos, y_milli: MilliPos, label?: str(1..128), duration_ms: 500..30000, pace_stream?: StreamId, say_index?: SayIndex}` | Requires `overlay.surface`. Moves the companion pointer along a smooth path to the target point and displays an optional short callout. |
| `overlay.highlight` | action | `{id: OverlayId, display_id: DisplayId, rect_milli: RectMilli, style: "circle" \| "underline" \| "box" \| "arrow", tone: OverlayTone, label?: str(1..128), anchor_window?: str(1..256), pace_stream?: StreamId, say_index?: SayIndex}` | Requires `overlay.surface`. Draws an animated annotation around a screen region. Renderer clamps `x + w` and `y + h` to `10000` (display edge) without overflowing onto adjacent displays. |
| `overlay.card` | action | `{id: OverlayId, display_id: DisplayId, x_milli: MilliPos, y_milli: MilliPos, title: str(1..128), markdown: str(1..8192), pinnable: bool, actions?: [0*4 {action_id: OverlayId, label: str(1..128)}]}` | Requires `overlay.surface`. Shows a floating draggable card (max 8 live cards, max 4 buttons per card). Button clicks emit `overlay.action`. |
| `overlay.sketch` | action | `{id: OverlayId, display_id: DisplayId, bounds_milli: RectMilli, format: "marks_v1" \| "script_v1", source: str(1..32768), pace_stream?: StreamId, say_index?: SayIndex, sound_cues: bool}` | Requires `overlay.surface`. Renders a 2D Core Animation sketch (`marks_v1` natively in S3a; `script_v1` via isolated `SoftmaxOverlayWorker` in S3b). Outcome result: `{id: OverlayId, part_ids: [0*2048 OverlayId]}`. |
| `overlay.figure` | action | `{id: OverlayId, display_id: DisplayId, bounds_milli: RectMilli, title?: str(1..128), parts: [1*32 OverlayFigurePart], interactive: bool, pace_stream?: StreamId, say_index?: SayIndex}` | Requires `overlay.surface`. Builds procedural 3D meshes in `SoftmaxOverlayWorker` (≤120k vertices/part, ≤32 parts) from closed typed `OverlayFigurePart` params and renders on the Metal stage. Outcome result: `{id: OverlayId, part_ids: [0*2048 OverlayId]}`. |
| `overlay.edit` | action | `{id: OverlayId, op: "recolor" \| "move" \| "scale" \| "erase" \| "redraw" \| "add" \| "highlight" \| "undo", target_part?: OverlayId, params: [0*16 OverlayParam]}` | Requires `overlay.surface`. Live-edits an existing sketch or figure in place without clearing the canvas using closed typed `OverlayParam` entries. |
| `overlay.pause` | action | `{id?: OverlayId}` | Requires `overlay.surface`. Holds animation at the current stroke boundary (barge-in safe). |
| `overlay.resume` | action | `{id?: OverlayId}` | Requires `overlay.surface`. Resumes a paused overlay animation. |
| `overlay.clear` | action | `{id?: OverlayId}` | Requires `overlay.surface`. Removes one item by `id`, or all live overlays when `id` is omitted. |
| `overlay.action` | event | `{id: OverlayId, action_id: OverlayId}` | Emitted when the user clicks an interactive button on an `overlay.card`. |
| `overlay.dismissed` | event | `{id?: OverlayId, reason: "user_escape" \| "user_close" \| "expired" \| "window_closed" \| "kill"}` | Emitted when the user or host clears one or all overlays. |

> **Catalog alignment note:** PR #286's initial `overlay.catalog.v1.json` and
> `spec/messages/overlay.cddl` already implement the `overlay` single-namespace
> catalog, exclusive resource `overlay.surface`, `RectMilli` (`0..10000`), and
> closed `overlay-param` list, but retain `recipe_json: tstr .size (1..8192)` on
> `overlay-figure-part` from draft 1. Before S3b qualification,
> `overlay.catalog.v1.json` (and its `.sha256` pin + `spec/fixtures/overlay/cases.json`)
> MUST be updated to use closed typed `OverlayFigurePart` parameters.

### Resource limits and error codes

- Maximum 64 active overlay items total (max 8 pinned cards, max 2 active 3D
  Metal stages simultaneously).
- `SoftmaxOverlayWorker` (S3b): `50 ms` wall-clock watchdog and `64 MB` RSS
  ceiling per 2D `script_v1`/edit build; `500 ms` wall-clock watchdog,
  `256 MB` RSS ceiling, `120,000` vertices/part, and `32` parts/scene per 3D
  figure build; 0 network/FS/TCC handles.
- Memory, vertex, or item-count overflow fails cleanly with
  `resource_exhausted`; watchdog expiry fails cleanly with `deadline_exceeded`
  (per [shared errors](../conventions.md#shared-errors)) and `SIGKILL`s +
  respawns `SoftmaxOverlayWorker` without affecting `Softmax.app`. Both the
  wall-clock watchdog and RSS ceiling are proved by `OverlaySandboxTests`
  (ADR-0049 S3b).

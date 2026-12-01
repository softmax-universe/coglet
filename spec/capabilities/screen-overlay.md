# Screen perception and native overlay capabilities (proposed)

> **Names on this page.** The prose says *adapter* and *router* ([ADR-0020](../../docs/adr/0020-vocabulary.md)). Identifiers, file names and wire names still say `surface` and `hub` until the rename lands; they mean the same things. The runtime's own dispatcher is called the *event router*.

Decision: [ADR-0049](../../docs/adr/0049-softmax-mac-companion-adapters.md).
Imports [common conventions](../conventions.md) and [adapter protocol](../surface-protocol.md).
`MUST`, `MUST NOT`, and `SHOULD` have their RFC 2119 meanings.
These capabilities are provisioned through [ADR-0022](../../docs/adr/0022-embedded-product-catalogs.md)
trusted product extension catalogs (`apps/softmax-mac/`). The frozen `spec-v0`
catalog (`bindings.json`) is unchanged. All capability names obey the existing
two-component `capability-name` grammar (`<component>.<component>`), and all
wire records obey the float-free, binary-free core deterministic CBOR profile.

---

## 1. Screen perception (`screen.perception`)

### Discovery and privacy contract

The `screen.perception` catalog entry advertises read `screen.active_window`,
actions `screen.capture` and `screen.document`, and events `screen.frame_ready`
and `screen.revoked`. It has no exclusive output resource; multiple coglets may
hold read-only grants subject to owner privacy policy.

- **Strict on-demand capture:** The adapter MUST NOT continuously record, poll,
  or buffer display pixels in the background. Capture occurs ONLY in response to
  an admitted `screen.capture` action or an explicit user-triggered capture
  hook (such as push-to-talk key-down when screen context is enabled in
  Settings).
- **No raw pixels on the CBOR wire:** Image bytes MUST NOT be embedded in CBOR
  envelopes (major type 2 is forbidden, and base64-encoded image payloads are
  forbidden). The adapter stores each captured image in a private, owner-scoped,
  memory-first or `0600` ephemeral local blob store (default TTL 300 s, hard
  cap 16 live frames per session) and returns an opaque 32-hex `frame_id` plus
  its 64-hex `sha256` digest. Out-of-band vision/LLM gateways or realtime media
  transports dereference `frame_id` only under the same authenticated owner and
  grant epoch.
- **Self-window exclusion:** On macOS (`ScreenCaptureKit`), the adapter MUST
  exclude every Softmax-owned `NSWindow` and `NSPanel` (Face, orb, PTT HUD,
  menu extra, overlay panels, consent cards) via `SCContentFilter` so Softmax
  UI never leaks into captured frames.
- **Settle sampling:** Before committing a frame, the adapter SHOULD run a
  bounded `SettleSampler` (default wait window `0..250 ms`, configurable per
  request via `settle_ms`) comparing consecutive display hashes so active window
  animations or scrolls finish before capture. Expiry of `settle_ms` captures
  the latest frame without failing.
- **Private owner-unicast events:** `screen.frame_ready` and `screen.revoked`
  are owner-unicast observations per [ADR-0038](../../docs/adr/0038-private-observation-ownership.md);
  delegation or wildcard subscription MUST NOT widen their audience.

### Integer coordinate convention

To preserve float-free deterministic CBOR across Retina/non-Retina and
multi-display layouts, all rectangles and points use closed integer records:

```idl
RectPx
  display_id  u64        # Opaque stable display identifier for this session
  x           i64        # Logical points in global display coordinates
  y           i64
  width       u64        # 1..32768
  height      u64        # 1..32768
  scale_milli u64        # Backing scale factor * 1000 (e.g. 2000 for 2x Retina)
```

Normalized coordinates inside a display or window use **milli-units**
(`0..10000` representing `0.0000..1.0000`), never IEEE-754 floats.

### Reads, actions, and events

| Operation | Direction | Args / Payload | Semantics & bounds |
|---|---|---|---|
| `screen.active_window` | read | `{}` → `{display_id, app_bundle_id, app_name, window_title, bounds: RectPx, has_document_url: bool, private_window: bool}` | Metadata only; no pixels. Strings capped at 256 UTF-8 bytes. Password-manager/private-browsing windows set `private_window=true` and redact `window_title` to `""`. |
| `screen.capture` | action | `{scope: "active_display" \| "active_window" \| "cursor_display", settle_ms: 0..250, max_edge_px: 512..2560}` | Captures one frame on demand. Fails `permission_denied` if macOS Screen Recording is not granted or if the target window is marked `private_window=true` by policy. Outcome result: `{frame_id, sha256, mime: "image/jpeg" \| "image/png", width_px, height_px, bounds: RectPx, app_bundle_id, window_title, expires_ms}`. |
| `screen.document` | action | `{max_bytes: 1024..65536, max_pages: 1..32}` | Separate grant required. Resolves the frontmost window's backing document URL (via Accessibility `AXDocument` or app metadata) and extracts UTF-8 text (e.g. `PDFKit` for PDFs, bounded UTF-8 read for text/markdown/spreadsheets). Never walks Desktop/Documents/Downloads unsolicited. Fails `permission_denied` if folder TCC or grant is absent, `not_found` if frontmost window has no backing file. Outcome result: `{doc_sha256, mime, title, page_count, truncated: bool, text}`. |
| `screen.frame_ready` | event | `{frame_id, sha256, trigger: "ptt" \| "action", bounds: RectPx, app_bundle_id, expires_ms}` | Emitted when a PTT-coupled or admitted capture completes. |
| `screen.revoked` | event | `{reason: "tcc_revoked" \| "policy_disabled" \| "session_closed"}` | Emitted when Screen Recording permission or user toggle is revoked; adapter immediately purges cached frames. |

### Limits and replay

- `screen.capture` rate limit: at most 4 admitted captures per 10 seconds per
  coglet; overflow fails `resource_exhausted`.
- Replay reads recorded metadata and `sha256`/`frame_id` from the step journal
  and never re-invokes `ScreenCaptureKit` or reads local files.

---

## 2. Native screen overlay (`display.overlay`)

### Discovery and exclusive resource

The `display.overlay` catalog entry advertises read `overlay.state`, actions
`overlay.point`, `overlay.highlight`, `overlay.card`, `overlay.sketch`,
`overlay.figure`, `overlay.edit`, `overlay.pause`, `overlay.resume`, and
`overlay.clear`, and events `overlay.action` and `overlay.dismissed`.

- **Exclusive resource:** `display.overlay`. Only one coglet (typically Face)
  may hold `display.overlay` at a time so pointers, annotations, and 3D figures
  never collide across coglets.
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

### Zero-WebView native execution engines

To avoid `WKWebView` memory, focus, and process overhead while supporting rich
explanatory visuals, `apps/softmax-mac` implements two sandboxed native
renderers behind `display.overlay`:

1. **2D Sketch Renderer (JavaScriptCore → Core Text + Core Animation):**
   - Runs a curated, version-pinned drawing runtime inside a dedicated
     **JavaScriptCore (`JSC`)** VM with **no network, no filesystem, no
     process bridge**, and only a minimal deterministic `__host` surface
     (monotonic clock, Core Text text/path measurement, render-command drain).
   - Accepts either structured declarative marks (preferred for replay
     simplicity) or bounded drawing scripts (max 32,768 UTF-8 bytes, hard
     execution budget 50 ms per step / 2,048 marks per canvas).
   - Drains paint records directly into native `CALayer` strokes, tapered pens,
     wobbly shapes, watercolor washes, graphs, timelines, and pinned cards.
   - Assigns stable sequential part IDs (`p1`, `p2`, …) and mark IDs (`m0`,
     `m1`, …) so subsequent `overlay.edit` calls can modify an existing drawing
     in place.
2. **3D Figure Renderer (Background JSC Geometry Kernel → Apple Metal):**
   - Runs a tree-shaken procedural geometry library (e.g., Three.js geometry
     slice) inside a **separate background JSC queue** purely to generate typed
     `positions`, `normals`, `uvs`, and `indices` buffers from declarative
     recipes.
   - **Hard geometry cap:** At most **120,000 vertices per part** and **32
     parts per scene**; runaway recipes (e.g. pathological coils or
     subdivisions) fail `resource_exhausted` before allocation reaches Metal.
   - Hands raw buffers directly to a native **Metal** stage (`MTKView` /
     `CAMetalLayer`) inside a floating interactive card where the user can
     orbit/zoom with pointer drag.

### Speech pacing and scroll-following

- **Speech pacing (`pace_stream`):** Any `overlay.point`, `overlay.highlight`,
  `overlay.sketch`, or `overlay.figure` action MAY supply an optional
  `pace_stream` (matching an active `speech.control` / `speech.session` stream
  ID) and beat markers (`say_index`). The adapter releases strokes/moves in
  lockstep with native `speech.position` playback progress. On `speech.barge_in`,
  the adapter immediately pauses drawing at the current stroke boundary (without
  wiping already-drawn marks) until `overlay.resume`, `overlay.edit`, or
  `overlay.clear` arrives.
- **Scroll-following (`anchor_window`):** When an annotation targets a specific
  window (`anchor_window` + optional Accessibility element anchor) and macOS
  Accessibility is granted, the adapter attaches a lightweight scroll watcher
  that translates anchored marks by the window's scroll delta and hides marks
  when the target window closes or moves behind another space.

### Operations

| Operation | Direction | Args / Payload | Semantics & bounds |
|---|---|---|---|
| `overlay.state` | read | `{}` → `{visible: bool, paused: bool, display_ids: [u64], items: [{id, kind, display_id, bounds: RectPx, part_count}]}` | Returns up to 64 live overlay items. |
| `overlay.point` | action | `{id, display_id, x_milli: 0..10000, y_milli: 0..10000, label?: str(1..128), duration_ms: 500..30000, pace_stream?: Id}` | Moves the companion pointer along a smooth path to the target point and displays an optional short callout. |
| `overlay.highlight` | action | `{id, display_id, rect_milli: {x, y, w, h}, style: "circle" \| "underline" \| "box" \| "arrow", tone: ToneToken, label?: str(1..128), anchor_window?: str, pace_stream?: Id}` | Draws an animated annotation around a screen region. `ToneToken` is a closed palette enum (`ink`, `mint`, `amber`, `coral`, `sky`, `violet`, `grey`). |
| `overlay.card` | action | `{id, display_id, x_milli: 0..10000, y_milli: 0..10000, title: str(1..128), markdown: str(1..8192), pinnable: bool, actions?: [{action_id, label}]}` | Shows a floating draggable card (max 8 live cards, max 4 buttons per card). Button clicks emit `overlay.action`. |
| `overlay.sketch` | action | `{id, display_id, bounds_milli: {x, y, w, h}, format: "marks_v1" \| "script_v1", source: str(1..32768), pace_stream?: Id, sound_cues: bool}` | Renders a 2D Core Animation sketch via the zero-network JSC engine. Returns `{id, part_ids: [str]}` in outcome result. |
| `overlay.figure` | action | `{id, display_id, bounds_milli: {x, y, w, h}, title?: str(1..128), parts: [{part_id, kind, recipe_json: str(1..8192)}], interactive: bool, pace_stream?: Id}` | Builds procedural 3D meshes in the background JSC kernel (≤120k vertices/part, ≤32 parts) and renders on the Metal stage. |
| `overlay.edit` | action | `{id, op: "recolor" \| "move" \| "scale" \| "erase" \| "redraw" \| "add" \| "highlight" \| "undo", target_part?: str, params: ProfileMap}` | Live-edits an existing sketch or figure in place without clearing the canvas. |
| `overlay.pause` | action | `{id?: str}` | Holds animation at the current stroke boundary (barge-in safe). |
| `overlay.resume` | action | `{id?: str}` | Resumes a paused overlay animation. |
| `overlay.clear` | action | `{id?: str}` | Removes one item by `id`, or all live overlays when `id` is omitted. |
| `overlay.action` | event | `{id, action_id}` | Emitted when the user clicks an interactive button on an `overlay.card`. |
| `overlay.dismissed` | event | `{id?: str, reason: "user_escape" \| "user_close" \| "expired" \| "window_closed" \| "kill"}` | Emitted when the user or host clears one or all overlays. |

### Resource limits

- Maximum 64 active overlay items total (max 8 pinned cards, max 2 active 3D
  Metal stages simultaneously).
- JSC 2D sandbox: 50 ms CPU ceiling per script/edit call, 16 MB heap ceiling,
  0 network/FS handles.
- JSC 3D geometry kernel: 120,000 vertices/part, 32 parts/scene, 500 ms build
  timeout per figure.
- Overflow or timeout fails cleanly with `resource_exhausted` or `timeout` and
  tears down the offending VM context without affecting `Softmax.app`.

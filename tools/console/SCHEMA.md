# Topology document — application schema v1

**Application-only. Not a runtime protocol spec or a change to `spec/`.**
Normative validators: `schema.py` (server) and `model.js` (browser imports/exports).
They are kept in parity by `tests/invalid_corpus.json`, a shared corpus of valid, invalid and raw-text
cases run against `schema.py` by `tests/test_console.py` (`CorpusParityTests`) and against `model.js`
by `tests/model.test.mjs` (`node --test tools/console/tests/*.test.mjs`; also run in the `docs` CI job).
Add a case there whenever either validator changes.
The shipped, complete example is `fixtures/demo.json`.

## Envelope

| Field | Required | Meaning |
|---|---|---|
| `schemaVersion` | yes | Number `1`; unsupported versions are rejected. |
| `title` | no | Display text. |
| `root` | yes | ID of a `world` node. |
| `nodes` | yes | 1–500 node objects. |
| `edges` | yes | 0–1500 synthetic edges. |
| `presence` | yes | Snapshot below. |
| `layout` | yes | `{ "regions": [...] }`, 0–100 open regions. Empty is valid: use + World or Find. |

IDs of **nodes, edges and regions share one globally unique namespace**, are nonempty strings ≤128
characters, and compare exactly/case-sensitively. Use device-qualified coglet identities (`mac.voice`,
`phone.voice`), even if human labels are the same. JSON keys must not be duplicated.

## Nodes

Required: `id`, nonempty string `label`, `kind`, `children` (unique node ID references; empty on leaves),
`position: {"x": number, "y": number}`.

`position` is the object's **canonical local drawing position** inside any referring region. It is not a
physical location, runtime placement, or parent-specific override. Dragging changes this same position in
all referring views (including duplicated regions), and static/animated incident edges follow. Interactive
movement clamps x to 12–510 and y to 24–300; import accepts the wider coordinate bounds below without
silently clamping. Escape/pointer cancellation/capture loss restores the pre-drag position. Export saves
committed positions in `nodes`, not a separate layout sidecar. Child membership comes entirely from
these references; the renderer contains no named household/group children.

| Kind | Allowed children |
|---|---|
| `world` | `device`, `assembly` |
| `device` | `runtime`, `surface` |
| `runtime` | `coglet` |
| `assembly` | `assembly`, `coglet`, `surface` |
| `coglet` | none |
| `surface` | none |

All containment graphs must be acyclic. Every device has exactly one world owner; every runtime has
exactly one device owner; every coglet has exactly one runtime owner; every surface has exactly one device
owner. Logical assembly references are additional memberships, **not physical ownership**. Assemblies need
at least one world/assembly parent and may be shared. There can be additional world nodes addressable by
Find; `root` identifies the default world. Grouping never migrates a runtime, coglet or surface.

Optional fields:

- `visual`: `card` (default), `mac`, `phone`, `dog`, `hub`, `mini`. Selects a schematic device/group
  visual, not children. Runtime/Coglet/surface structures are selected by `kind` regardless of this hint:
  hosting frame/slots, executable body/pins, and I/O panel/ports/inset preview respectively.
- `status`: `running`, `stopped`, `unknown` (default unknown).
- `connection`: `connected`, `disconnected`, `unknown` (default unknown).
- `description`: string. A short excerpt is shown on card visuals; inspector retains full text.
- `preview`: object conventionally with string `caption` and `expression`. Caption is displayed on root
  device previews; the Mac/phone illustration is currently one static attentive expression, not an expression
  interpreter. No file URLs, HTML, images, scripts or external embeds are loaded from this field.
- `state`, `metrics`, `logs`: bounded JSON observations. Recommended `state`/`metrics` objects and `logs`
  array of `{ "time": "00:18.012", "message": "Synthetic step committed" }`. The inspector displays the exact
  values; missing fields are shown as `unknown`. Leaf interiors show short excerpts, with full data available
  from the inspector. No log lines or metrics are invented by the renderer.

Additional JSON fields are retained on export and shown in the inspector, not evaluated as code. The size
and depth bounds still apply. Names/labels are always text nodes, never interpolated HTML.

## Edges

Required: `id`, `source` and `target` (existing node IDs). Optional:

- `label`: display text (tooltip).
- `flow`: `active` (animated mint signal), `idle` (dim line), `unknown` (dotted grey line); default unknown.
- `observation`: bounded synthetic metadata, retained as data on export.

An edge is drawn in any region where **both endpoints are direct visible child references**. Cross-level
edges are retained in the file, not silently promoted to device-level connections. Add explicit device-level
edges if you want those visible in World. Dashed inter-region links instead describe parent-view navigation,
not message traffic. Animation does not claim that a real message was delivered.

## Presence

```json
{
  "known": true,
  "attention": "hub.router",
  "present": ["mac.voice", "mac.avatar"],
  "limit": 4
}
```

`known` is a required boolean. `attention` is a required coglet ID (or `null` for unknown snapshot).
Known snapshots require a non-null attention. `present` is a required unique array of existing **coglet**
IDs. `limit` is a required integer 0–255; explicit set size must not exceed it. Attention is implicitly
present, must **not** be in `present`, and does **not** count toward `limit` (ADR-0036).

`known: false` yields **unknown**, not absence, throughout the overlay. An empty explicit set with known
attention is meaningful: only attention is implicitly present. Device/runtime/group presence is the union
of descendant coglet references, including attention. Halos indicate that union, not every individual child.
Presence has no effect on `status`, `connection`, synthetic edges, physical placement, or grants.

## Layout

```json
{
  "regions": [
    {"id": "view-world", "node": "world", "x": 35, "y": 45},
    {"id": "view-mac", "node": "mac", "x": 780, "y": 105, "parent": "view-world"}
  ]
}
```

Each region has a globally unique `id`, an existing `node` reference, and plane-space `x`/`y`.
Optional `parent` is an existing region ID or null. Region-parent cycles are invalid. Parent links describe
navigation only; closing a parent detaches child views without closing or moving them. Export serializes
current open regions and exact numerical coordinates; import/reload uses those coordinates. Subpixel
CSS display serialization may round by less than .001 design units. Zoom/pan and inspector/overlay state
are session UI state, not exported layout. Import fits the open-region bounding box to the viewport.

## Bounds and failure handling

- File ≤1,000,000 UTF-8 bytes. Server reads at most that limit +1. Browser checks `File.size` before reading.
- JSON nesting depth ≤24; strings ≤4096 characters; keys ≤128 characters; any collection ≤4000 entries.
- All JSON numbers finite, absolute value ≤10^15. Coordinates must be finite numeric values (not booleans
  or numeric strings), with absolute value ≤100,000. Recommended visible positions are much smaller.
- IDs and references are validated before rendering. Physical owner uniqueness, allowed containment kinds,
  containment cycles and region-parent cycles are checked independently.
- Invalid or unsupported import/reload **empties the previous topology and inspector**. Source status
  explicitly says error, never success or an unlabeled prior snapshot. Valid import/reload recovers.
- Export is a browser download of this same envelope. Pretty formatting falls back to compact JSON
  when whitespace would exceed the byte cap. If added views make even compact output too large, a
  visible `Not exported` error preserves the current workspace; close extra views or reduce the document
  and retry. There is no server-side save/upload endpoint.

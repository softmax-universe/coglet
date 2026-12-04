# Console / Observatory

A local, file-driven **topology design workspace**, based on the Observatory direction.
The default mode has no build, framework, CDN, runtime connection, terminal, or runtime controls.
Its file observations are synthetic. An opt-in [live read-only mode](LIVE.md) follows an explicit
private router export and inspects logs through the existing authorized manage port.
This does **not** define a new runtime protocol. Existing `tools/visualizer` remains the trace inspector.

## Launch

From the repository root, with Python 3.10+:

```sh
python3 tools/console/server.py
```

Open **http://127.0.0.1:8765**. Stop with Ctrl-C. A different port or exact startup JSON descriptor is supported:

```sh
python3 tools/console/server.py --port 8766 --topology /absolute/path/my-topology.json
```

The default descriptor is `tools/console/fixtures/demo.json`, regardless of the current working directory.
For a local preview forwarder that preserves a different browser Host header, opt in to that **exact**
loopback authority (repeat `--allow-host` for multiple explicit aliases):

```sh
python3 tools/console/server.py --port 8766 --allow-host 127.0.0.1:62259
```

Aliases require a literal `127.x.x.x:port` or `[::1]:port`, port 1–65535; no hostname, wildcard,
URL, path, credentials or implicit port is accepted. Defaults remain unchanged without this option.
The server binds **only `127.0.0.1`**. It serves a fixed asset allowlist and `/topology`; no directory listing,
request-selected filenames, uploads, write API, CORS allowance, or directory traversal. `/topology` rereads
only the descriptor chosen at startup, never a path from a query or request body. Host checking and a
same-origin CSP constrain browser access. Treat this as a personal loopback tool, not an authenticated
multi-user service. A local process with host-level access is outside its security boundary.

## Work with the topology

- **Single click** inspects actual file fields: identity, physical runtime, presence, state, metrics, logs,
  and the complete node object. Missing observations say **unknown**, not a fabricated healthy value.
- **Double-click / focused node Enter** opens that object's interior in another region. Parents and children
  remain open simultaneously, including arbitrary nested assemblies and device → runtime → coglet interiors.
- Drag a region title to move it; **× closes only that view**, never a runtime or coglet. Reopening an already
  visible object focuses its existing region. Initial files may contain multiple views of an object.
- Drag empty canvas to pan; wheel or **− / +** zoom; **Fit / F** frames all open regions.
- **Find / `/` / Ctrl-K (Cmd-K)** searches all labels, kinds and IDs. Enter opens the first match.
  **Esc** dismisses the inspector/dialogs; **?** opens help.
- **Presence** hides/shows only attention markings, not nodes, connections, or synthetic message signals.
  Warm solid = exact explicit presence; dashed = implicit attention; device/runtime/assembly halos aggregate
  descendant coglets; dotted grey **?** = unknown presence. Absent coglets still run and communicate.
  The attention coglet is excluded from the explicit `present` set and `limit`, per ADR-0036.
- **Reload source** rereads the startup JSON, replacing the whole workspace and local layout. It does not
  watch automatically. The source indicator distinguishes server-file reload from browser import.
- **Import JSON** reads a browser-selected local file without uploading it. Invalid imports/reloads clear
  the old topology and inspector and report an error. Reload or a valid import recovers.
- **Export JSON** downloads the topology with the current open-region layout, in the same format as import.
  It never overwrites the source. Save the download to your chosen file yourself, or use it as the next startup
  descriptor. Closing a parent detaches its surviving child views; it does not close them.

### Edit-on-disk example

Copy `fixtures/demo.json` to a working file and launch with `--topology` pointing to it. In that file:

1. Change the node with `id: "dog"` to `"label": "Garden rover"` and change its `preview.caption`.
2. Add a node:

```json
{
  "id": "garden-planning",
  "kind": "assembly",
  "label": "Garden planning",
  "children": ["dog.perception", "home.camera"],
  "position": {"x": 40, "y": 340},
  "description": "Logical grouping across two devices"
}
```

3. Add `"garden-planning"` to the root world's `children` list. Click **Reload source**.
   The new group appears without any JavaScript edits. Double-click it to see its two references.
   `dog.perception` remains owned by `dog.runtime`, and `home.camera` by `home.runtime`.
4. Arrange regions, **Export JSON**, and import that download to retain both topology and placement.

See [SCHEMA.md](SCHEMA.md) for the full application-only contract.

## Visual grammar and movement

The Observatory canvas uses **hosting frames with slots for runtimes**, **chamfered executable
components with pins for Coglets**, and **I/O panels with inset synthetic previews and input/output
ports for surfaces**. `kind` selects these structures; a `visual` hint cannot turn a runtime into a
device illustration. Device silhouettes and logical assembly cards remain distinct from these roles.
Click selects the canonical identity in all visible instances; double-click drills into a separate region.

Drag a component body to move its canonical JSON `position`. All physical/logical/duplicate views and
both static and animated incident edges update together. Screen-space movement is converted through
the SVG transform under zoom. Interactive positions clamp to x=12–510, y=24–300 so the footprint stays
inside a region. Imported/file coordinates retain their original values until moved. **Esc**, pointer
cancellation or lost capture rolls the move back; pointer release commits only the local arrangement.
Export includes component positions and region positions. No membership or physical owner changes.

## Tests

From the repository root:

```sh
python3 -m unittest discover -s tools/console/tests -v
uv run --with playwright playwright install chromium  # if no system Chrome/Chromium is installed
uv run --with playwright python tools/console/tests/browser_smoke.py
uv run --with playwright python tools/console/tests/component_drag.py
```

Browser tests use `CONSOLE_BROWSER` if set, otherwise system Chrome/Chromium, otherwise Playwright's
installed Chromium. There is no browser download at application startup.
`uv` and its test-only Playwright dependency need to be available/cached; the application itself has no
third-party Python or JavaScript dependencies and makes no external requests. Tests own an ephemeral
loopback server, temporary topology and browser and tear them down in `finally` blocks.

Screenshots are written to `tools/console/screenshots/desktop.png` (1600 × 1150) and
`640-wide.png` (640 × 960). Override output with `browser_smoke.py --screenshots /your/output`.

Named Python acceptance covers valid schema, duplicate IDs, references, containment types/cycles,
malformed types, bounds, presence exclusions/limits, changed-source reload, custom file paths, the real
CLI entry point, exact read allowlist, Host checking, and refusal of upload/write methods.
Browser checks cover concurrent levels and independent close, inspector file observations, exact and
aggregate presence, absent flowing edges, overlay independence, pan/zoom/fit, keyboard search/help/Escape,
region dragging and JSON round-trip, custom recursive grouping without code changes, hostile text escaping,
invalid import/source error clearing and recovery, unknown observations, no fake terminal/runtime controls,
no external requests, no JavaScript errors, and desktop/640-wide interaction.

## Deliberate limits

- This is an offline designer and observer, not a runtime implementation. Animations and screen previews
  are schematic synthetic visuals, not remote screen capture or a simulated execution engine. Labels and
  captions come from the file. Logs/metrics do not advance over time.
- Topology editing is through JSON, not an in-canvas membership editor. Region and component movement
  are interactive; membership is edited in the file. Node coordinates are canonical across referring views.
- Regions have a fixed 700 × 490 design-space frame. Keep normal node positions around x=30–500,
  y=40–340; very large valid coordinates can be outside the visible interior. There is no automatic graph
  layout. At 640 wide, Fit is an overview; zoom/pan and Find are the detail-navigation tools.
- One presence snapshot per document, not multiple cogent identities. No transport, grant, routing,
  management, presence mutation API, replay, or execution semantics are implied by this application schema.
- No autosave, browser persistence, undo, or writes to arbitrary host files. Export before Reload or closing
  the tab if you want to keep arrangement changes.

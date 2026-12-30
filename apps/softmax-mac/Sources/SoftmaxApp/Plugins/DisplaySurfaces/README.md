# Display surface adapters

## Map

`display.show_map` opens a native MapKit window owned by the display plugin.
`display.update_map` replaces its complete map model in place, preserving the
window id and title. Only maps opened by the same agent tool dispatcher may be
updated. Existing `display.list` and `display.close` include these windows;
disabling Display surfaces closes them too.

Example arguments for `display.show_map`:

```json
{
  "title": "Locations",
  "map": {
    "style": "standard",
    "region": {
      "center": {"latitude": 0, "longitude": 0},
      "latitudeDelta": 2,
      "longitudeDelta": 2
    },
    "pins": [{"coordinate": {"latitude": 0, "longitude": 0}, "label": "Origin"}],
    "route": {
      "coordinates": [{"latitude": 0, "longitude": 0}, {"latitude": 1, "longitude": 1}],
      "label": "Suggested route",
      "etaSeconds": 300
    }
  }
}
```

An update takes `id` from the show result and the same complete `map` object;
omit `route` to remove it. Styles are `standard`, `satellite`, and `hybrid`.
Region deltas are positive degrees, at most 180 latitude / 360 longitude.
Pins are bounded to 100, routes to 2–2000 coordinates, labels to 256 UTF-8
bytes, and the encoded map argument to 256 KiB. Coordinates must be finite
and within latitude ±90 / longitude ±180. ETA is optional, caller-supplied
seconds (0–31,536,000), visibly identified as supplied rather than live traffic.

No current-location permission, geocoding, or directions request is made.
MapKit supplies map imagery; the user-initiated Open in Maps action opens the
first pin, or region center when there are no pins, in Apple Maps. It does not
transfer the supplied route as navigation directions. Selected markers show
wrapping, scrollable callout text using Settings Text size and Appearance.
Closing a window clears delegates, annotations, overlays and the view hierarchy.

# Image editor display adapter

`display.edit_image` opens an image editor in the existing display plugin. It
accepts `url`, optional `title` and optional `recipe`. `display.annotate_image`
replaces the complete recipe of an editor opened by that same dispatcher using
`id` and `recipe`; it cannot edit another dispatcher's or a user-opened window.
List, close, eviction, disablement and capture exclusion use the existing host.
No new permissions or entitlements are needed.

Example recipe (all coordinates normalized from the **oriented original's
 top-left**, independent of crop and output size):

```json
{
  "crop": {"x": 0.1, "y": 0.1, "width": 0.8, "height": 0.8},
  "outputWidth": 1280,
  "annotations": [
    {"kind": "box", "rect": {"x": 0.2, "y": 0.2, "width": 0.3, "height": 0.2}},
    {"kind": "text", "rect": {"x": 0.2, "y": 0.5, "width": 0.4, "height": 0.1}, "text": "Callout"}
  ]
}
```

Omitted crop means full image; omitted annotations means no marks. Omitted
outputWidth preserves crop pixels. Output width is 1–4096 pixels, with both
output edges capped at 4096. Input uses the existing 64 MiB URL loader and
redirect policy, then ImageIO downsamples to a maximum 4096-pixel edge and
applies EXIF orientation. This is a bounded editor, not a full-resolution
archival editor. Up to 100 marks and 512 UTF-8 bytes per text callout are
accepted. Zero-area or out-of-bounds rectangles are refused before mutation.

Choose Crop or a mark tool and drag on the original. Aspect offers original,
square, 4:3 and 16:9 centered crops; Resize changes output width while preserving
crop aspect. Arrows run from the rectangle's top-left to bottom-right. Edit mode
shows the original coordinate space with the crop boundary; Side by side and
Slider show the rendered result. Undo retains up to 50 recipes, Reset restores
the original. The editor inherits Settings Appearance and Text size. Controls
scroll horizontally and the whole editor scrolls vertically at small sizes.

Copy PNG, drag-out PNG and Save as export **only flattened edited pixels**, never
a recipe or the original metadata. Save as is a user-selected destination;
Cogent tools do not write files. Edits remain in memory until close, and never
change the source file. Blur and pixelation are visual obscuring effects, **not
secure secret removal**; both the UI and tool description warn about this.

# 3D scene surface

`display.show_3d` opens a SceneKit window. `display.update_3d` takes `id` and a
complete `scene`, and only updates scenes the same dispatcher opened. An
unchanged model and camera keep the person's view; a changed camera flies there
(it jumps with Reduce Motion). The result lists up to 64 part names, for
`highlight`, `pins` and `camera.part`.

```json
{
  "title": "Desk",
  "scene": {
    "parts": [
      {"id": "top", "shape": "box", "size": [2, 0.1, 1], "position": [0, 1, 0], "color": "#8B5A2B"},
      {"id": "lamp", "shape": "cone", "size": [0.3, 0.3, 0.3], "position": [0.7, 1.2, 0]}
    ],
    "lighting": "studio",
    "camera": {"part": "lamp", "yaw": 45, "pitch": 25},
    "highlight": ["lamp"],
    "pins": [{"label": "Lamp", "part": "lamp"}]
  }
}
```

Shapes are `box`, `sphere`, `cylinder`, `cone`, `capsule`, `torus` and `plane`;
lighting is `studio`, `soft` or `dramatic`. Instead of `parts`, `model` is the
`file://` URL of a `.usdz` or `.obj` of at most 32 MiB, admitted by the same
folder rules as other local files. OBJ materials are ignored, so only its shape
is shown. glTF is not supported. A scene has at most 64 parts, 16 pins and 32
highlights.

Drag orbits; Shift-, Option- or right-drag pans; scroll or pinch zooms. With the
scene focused, arrow keys orbit, `+`/`-` zoom and `0` resets. Closing the window
detaches the scene from its view and drops every node.
## Audio

`display.show_audio` opens a window with a scrubbable waveform, play/pause,
ten-second skips, speeds from 0.75x to 2x and, when entries are supplied, a
transcript that highlights the entry being played. It opens paused.

```json
{"url": "https://example.com/note.m4a",
 "transcript": [{"start": 0, "end": 1.5, "text": "Hello"}]}
```

`display.seek_audio` takes that window's `id` and `seconds`; `span` (a zero-based
transcript index) keeps one entry highlighted until the next seek or play.
A transcript holds at most 150 entries and 8192 UTF-8 bytes of text, so that the
planner can write the call: give segments, not words, for longer audio.
Softmax does not transcribe or record: the caller supplies the words and times.
The whole file is read first, with the same redirect check and 64 MiB limit as
images, and may last at most one hour. A file opened from Settings, or without a
`kind`, gets this window; `display.show` with kind `movie` is unchanged. Closing
the window stops playback and drops the audio.

# Screen annotations

`display.annotate_screen` draws temporary marks (`highlight`, `circle`, `arrow`,
numbered `callout`, pulsing `pointer`) over any window, and
`display.clear_annotations` removes them. Each call replaces the earlier marks.

```json
{"marks": [{"kind": "callout", "frame": {"x": 40, "y": 80, "width": 120, "height": 32}, "label": "Save"}],
 "targetFrame": {"x": 200, "y": 120, "width": 900, "height": 600}, "ttl": 10}
```

Frames are screen points with a top-left origin and y down, as in
`screen.active_window` bounds (not screenshot pixels). `targetFrame` is a window's
bounds at the time of the call: mark frames are relative to it and the window is
not tracked.

The panels are click-through, never key, and excluded from Softmax's screen
capture. Marks go away after `ttl` seconds (default 10, 1-60), from **Dismiss
Overlay** in the status menu, on Escape, when the displays change, or when Display
surfaces is switched off. Escape pressed in another app is seen only where macOS
already trusts Softmax for Accessibility; nothing prompts for it.

# Code, diff and terminal output

`display.show_code`, `display.show_diff` and `display.append_log` open read-only
monospaced windows that follow Settings Text size and Appearance. Each call takes
at most 8192 UTF-8 bytes. A log keeps its newest 64 KiB / 2000 lines; only ANSI
foreground colours are kept (red, or the accent for any other colour), and other
control sequences are dropped. Highlighting is a small keyword, string and comment
pass, not a parser. Line numbers in a diff count lines of the diff text.

A diff opened with `review: true` has Approve and Reject per hunk. The choice is
final, is read with `display.diff_decisions` until the window closes, and applies
no patch. Copy and Export take the whole text or the retained log tail.

<<<<<<< 4f899a7f7591ba51d4135b0d0ffd3e84126f4bb1

## Offline interactive UI

`display.show_ui` accepts `html` (128 KiB UTF-8), optional JSON object `state`
(32 KiB encoded) and `title`. It returns an id owned by that tool dispatcher.
Only inline HTML strings are admitted; assets must be inline CSS/SVG/Canvas or
image data URLs. No new entitlement or permission is required.

```javascript
const button = document.querySelector('button');
button.onclick = () => window.softmax.emit('selection', {value: 'blue'});
addEventListener('softmax:state', e => { button.textContent = e.detail.label; });
```

`display.update_ui({id, state, patch: false})` replaces state without navigation;
`patch: true` shallow-merges keys, removing keys whose value is null. The
internal parent-to-frame RPC is `display.update`; the page reads
`window.softmax.state` and receives `softmax:state`. No script source is
accepted by the update API. Responsive pages should use `--softmax-text-size`,
`--softmax-background` and `--softmax-foreground`; system colors follow Appearance
and the native wrapper scales for larger text sizes.

The page has an opaque origin in a script-only sandbox, inside a separate
nonpersistent WebKit store. CSP, a deny-all resource rule list and navigation
policy independently constrain loads. Popups, forms, nested frames, workers,
WebRTC, file input and media capture are unavailable. Host file access is never
granted. Closing/disabling/evicting removes handlers, stops loading and fences
late messages. Events are object-only (4 KiB, named with 1–64 ASCII letters,
digits, underscore or hyphen), limited to 20/second per window.

While the existing Computer domain is registered, interactions become
`display.ui_interaction` proactive domain observations with `surface_id`, `event`
and `value`. These are untrusted UI data, not authorization or tool calls. The
existing router supplies the source identity and routes them to the cogent.
The writer has a 32-event cap and never reconnects/replays events; disconnected
interactions are dropped. Native tests cover sandbox geometry and state delivery;
core tests cover admission, ownership, patching and close fences.
=======
## Native PDFs

`display.show_pdf` opens an admitted local `file://` PDF, never a network URL.
Limits: 32 MiB, 2000 pages, no encrypted/locked documents. `display.update_pdf`
accepts its `id` and optional one-based `page`, literal `search`, `callout` text
attached to matches, and `sidebar` (`none`, `outline`, `thumbnails`). An empty
search clears highlights and callouts; a new search replaces them. Search caps
at 200 matches / four million UTF-16 code units and reports `truncated`.
Callouts are in-memory only, persist until cleared/replaced/closed, and are
never saved back to the file. PDF link and form annotations are stripped from
the private snapshot; external destinations are not opened.

Both tools return `state` with current one-based `page`, `pages`, selected text
(up to 4096 UTF-8 bytes), `matches` and `truncated`. Call `display.update_pdf`
with only `id` to poll user navigation/selection; `display.list` includes the
same state. Tools cannot inspect or update windows another tool set opened.
Settings Text size and Appearance apply to chrome, not PDF document typography.
Closing the window releases its PDF document, observations and annotations.
>>>>>>> dc2cc977777cd2194c6ff3f523a6b50265f66bdf

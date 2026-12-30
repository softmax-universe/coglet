# Map display adapter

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

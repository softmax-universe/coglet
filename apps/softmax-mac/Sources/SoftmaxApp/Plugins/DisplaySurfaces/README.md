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

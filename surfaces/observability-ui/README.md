# Coglet Observability UI (`@coglet/observability-ui`)

Read-only, framework-free ES module canvas for observing arbitrary-depth `Cogent.Coglet...` hierarchies. Zero build step, zero runtime dependencies, zero `innerHTML` for data, and 120fps-safe vector SVG semantic zoom.

## Mount and update

Serve this directory as static files, link `styles.css`, then:

```js
import { createObservabilityUI } from './index.mjs';

const ui = createObservabilityUI(document.querySelector('#app'));
ui.update(snapshot); // ObservabilitySnapshot with required `scope`, `root`, `edges`
// On teardown:
ui.destroy();
```

Open `example.html` via any static server (`python3 -m http.server 8080` inside this directory) for an interactive demo and local client-side `Import JSON` loader (`<= 2 MiB`, never uploaded).

## Settled interaction & telemetry contract

- **Recursive dotted addressing**: Every node in `root` receives a canonical dot-separated address (`Cogent.Coglet.Coglet...`).
- **Stream filters**: `Data` (mint/cyan, ON), `Policy` (amber, ON), `Patches` (dark purple `#6d28d9`/`#8b46ff`, ON), and `Exceptions` (vivid red `#ef3b46`/`#ff5964`, **OFF by default**).
- **Click-to-toggle & multi-select flow isolation**: Single-click opens the floating side panel and shows only IN/OUT wires for that node/subtree; clicking the same card again closes the panel. `Shift`/`⌘`/`Ctrl`-click, `Shift`-drag marquee, or `+` peer buttons multi-select `2+` nodes and show only direct wires between them.
- **Minimized-by-default `I/O Contract & Schemas`**: Collapsed `<details>` accordion expanding to `IN` requests/events, `RESP` responses/outbound structs, and `ALARM` alarms/exceptions.
- **Standard `{ metrics, events, logs }`**: `Metrics` toggles between `Sparklines` and hover-crosshair `Graph` across `5m | 1h | 6h | 24h`; filterable typed `Events`; `WARN only` + text-filtered `Logs`. Missing fields stay explicit empty states rather than fabricated data.
- **Lifecycle & security**: Host apps own transport, auth, and redaction. Changing `scope` resets selection, panel state, and camera fit; same-scope `update()` preserves camera, selection, stream filters, and accordion/filter state. `destroy()` tears down all observers, `rAF` handles, and window listeners.

## Tests

```sh
node --test surfaces/observability-ui/test/*.test.mjs
uv run --with playwright python surfaces/observability-ui/test/test_browser.py
```

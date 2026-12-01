# Cogservatory (`apps/visualizer`)

Interactive **Softmax Dark Instrument** visualizer, directory, and simulator for distributed Cogents, peered Hubs (`Router + Optimizer`), mounted `/net/` adapters, deterministic Coglet steps, unforged refs, and ADR-0036 Presence & Attention.

## Quick start

```sh
cd apps/visualizer
npm install
npm run dev
```

Open **http://127.0.0.1:5173**.

## Real data vs. simulated mode

The TopBar always displays an explicit **Provenance Pill**:

- **`SYNTHETIC · SIM`**: Interactive client-side simulation modeling ADR-0036 Presence, ADR-0040 peered Hubs, Manage Port patching, and network partitions.
- **`REAL TRACE · WAMR`**: Real ABI trace exports from `coglet run` / `RuntimeService::export_trace` (1-click access to the repo's real WAMR fixtures in `tools/visualizer/tests/fixtures/`, or import any local `.json` trace file). Renders actual recorded steps, ADR-0035 SHA-256 tree hashes, hex-decoded `/data/*` files, and Gridbot observations—leaving unrecorded fields like Presence honestly `unknown`.
- **`LIVE · COGLETD`**: Connects live over loopback to an operator-started `tools/visualizer/server.py` observer (`http://127.0.0.1:8088/#<token>`) and polls `/api/snapshot` without bypassing origin or bearer-token guards.

## Core features

- **Cogents & Devices Browser**: Click the Cogent switcher or Provenance pill in the TopBar to switch Cogents (`Baby Bear`, `Studio Lab`), load real WAMR traces, connect to a live `cogletd` observer, or pair/detach additional devices (`Home Mini`, `iPad Pro`, `CAOS GPU Pod`).
- **Smooth Canvas Interaction**: Drag any runtime card body to arrange; single-click highlights; double-click opens the Inspector drawer; right-click opens a floating context menu for immediate actions.
- **Semantic Zoom / Runtime X-Ray**: Zoom past `115%` or click **X-Ray** (`X` for all) to reveal mounted `/net/<adapter>/` rails with hover-highlighted grant wires, Coglet modules with live step counters, tree hashes, compute meters, and unforged ref namespaces.
- **4 Playable Scenarios**: *Make me a torus*, *Presence handoff*, *Optimizer patch loop*, and *Partition & recovery*, plus an expandable **Message Bus** waterfall with correlation highlighting.

## Shortcuts

- `Space` — Play / Pause playback
- `←` / `→` — Step backward / forward
- `⌘K` or `/` — Command palette search
- `X` — Toggle X-Ray on all runtimes
- `P` — Toggle Presence halos
- `F` — Fit all runtimes to viewport
- `Esc` — Close dialogs / menus / inspector

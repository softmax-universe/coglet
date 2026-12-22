# Browser runtime (spike)

A Coglet runtime that runs in a web page. The page includes one script:

```html
<script type="module" src="https://SERVER/js/coglet-runtime.js"></script>
```

The script starts a Worker, connects it to the server it came from, and runs any
coglet the server launches there. This is an experiment, not a supported surface.
`dev/server.mjs` stands in for a router and authenticates nobody.

## What runs where

| Part | Role |
| --- | --- |
| `core/` | `coglet-runtime` built for `wasm32-wasip1`: admission, steps, journal, effects |
| `core/src/engine.rs`, `js/engine.js` | `coglet_engine::Engine` on the browser's WebAssembly engine |
| `core/src/meter.rs` | Adds deterministic fuel to a guest, because browsers offer none |
| `js/wasi.js` | The core's files: the journal, in the origin private file system |
| `js/worker.js` | Hosts coglets and holds the server link |
| `js/coglet-runtime.js` | The include: starts the Worker and adapts the page |
| `dev/` | Development server, launch packer, demo page, browser test |

Each guest is its own WebAssembly instance with its own memory. It reaches the
page only through capabilities: `page.click` events come from elements marked
`data-coglet-click`, and `page.render` sets text on elements marked
`data-coglet-output`.

## Run it

```sh
./build.sh
node dev/server.mjs             # then open http://localhost:8787
```

## Test it

The browser test needs Playwright with Chromium. The second command also replays
one script on the native WAMR interpreter and compares every step.

```sh
cargo test --locked --manifest-path core/Cargo.toml
cargo build --locked --manifest-path core/Cargo.toml --example native_parity
node dev/test.mjs ../../target/browser-runtime/debug/examples/native_parity
```

`build.sh` uses `target/browser-runtime`. Set `CARGO_TARGET_DIR` to that path for
the two `cargo` commands, or change the last argument.

## Known gaps

- No router link. The launch message is unsigned and the link is plain
  server-sent events plus POST.
- `memory.fill` and `memory.copy` cost one unit of fuel whatever their length.
  Only the page's watchdog stops a guest that abuses them, and it ends the whole
  Worker with every coglet in it. Nothing restarts it.
- Packages are engine-specific. `compute_mode` in the manifest names the engine's
  accounting, so a package built for WAMR is refused here.
- ABI 1.2 reads, Work and database coglets are refused.
- A step costs about 150 ms with a 1.3 MB guest, because the runtime hashes and
  compares the whole snapshot several times.
- Tested in Chromium only.

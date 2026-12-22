# Browser runtime (spike)

A Coglet runtime that runs in a web page. The page includes one script:

```html
<script type="module" src="https://SERVER/js/coglet-runtime.js"></script>
```

The script starts a Worker for the user who is signed in at that server. It
enrolls the tab as that user's device with the Coglet router and runs any coglet
the server launches there. If nobody is signed in, nothing starts. This is an
experiment, not a supported surface.

## Signing in and enrolling

1. The Worker asks the server who is signed in (`GET /session`).
2. It makes a device key and keeps it in IndexedDB, one per user.
3. It sends the public device ID to the server (`POST /enroll`). The server asks
   the router for a one-use invite bound to that ID.
4. It connects to the router over iroh, through a relay, and sends `hub.enroll`.
   Later connections need only the key.

Signing out revokes the device at the router and deletes the key. The router
would accept a new invite for a revoked key, so the server must never ask for one.
Each user has separate journals, also when two people share a browser.

`dev/router` runs the router's own kernel (`coglet_hub::kernel::Kernel`) behind a
local relay. `dev/server.mjs` accepts any name as a sign-in, so it binds to
loopback.

## What runs where

| Part | Role |
| --- | --- |
| `core/` | `coglet-runtime` built for `wasm32-wasip1`: admission, steps, journal, effects |
| `core/src/engine.rs`, `js/engine.js` | `coglet_engine::Engine` on the browser's WebAssembly engine |
| `core/src/meter.rs` | Adds deterministic fuel to a guest, because browsers offer none |
| `net/`, `js/router.js` | The router link: `coglet-proto` sessions over iroh and a relay WebSocket |
| `js/wasi.js` | The core's files: the journal, in the origin private file system |
| `js/worker.js` | Hosts coglets, and takes launches from the server |
| `js/coglet-runtime.js` | The include: starts the Worker and adapts the page |
| `dev/` | Development server and router, launch packer, demo page, browser test |

Each guest is its own WebAssembly instance with its own memory. It reaches the
page only through capabilities: `page.click` events come from elements marked
`data-coglet-click`, and `page.render` sets text on elements marked
`data-coglet-output`.

## Run it

```sh
./build.sh
node dev/server.mjs             # then open http://localhost:8787
```

`build.sh` needs `wasm-bindgen-cli` 0.2.130 and clang.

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

- Launches do not use the router link yet. They come from the web server as
  unsigned server-sent events. The router link carries enrollment and
  `hub.health`. Next is to serve `hub.provision`, `hub.install` and `hub.start`
  in the tab.
- The device key is readable by any script on the page's origin.
- A step that overruns its time limit ends the whole Worker. The page restarts
  it without that coglet and the server launches the others again. Chromium
  takes a few seconds to stop running Wasm, and the others wait for that.
- Packages are engine-specific. `compute_mode` in the manifest names the engine's
  accounting, so a package built for WAMR is refused here.
- ABI 1.2 reads, Work and database coglets are refused.
- A step costs about 150 ms with a 1.3 MB guest, because the runtime hashes and
  compares the whole snapshot several times.
- The core and the router link are separate Wasm modules, together about 2.6 MB
  compressed.
- Tested in Chromium only.

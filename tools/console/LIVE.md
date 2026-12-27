# Live Console

The Observatory UI is `tools/console`; `tools/visualizer` remains the separate ABI trace/replay inspector.
This mode observes a running reference router and its devices. It is not a runtime controller, remote
debug transport, independent replay proof, or synthetic topology pretending to execute.

## Operator setup

Add the optional `console` object to the existing private `coglet-hub serve STATE_DIR CONFIG.json`
startup configuration. Replace the example identifiers with exact existing identities:

```json
{
  "console": {
    "actor": "coglet:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
    "targets": ["coglet:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd"]
  }
}
```

This is a configuration fragment, not a complete router deployment. `targets` is an explicit unique
allowlist of 1–16 registered coglets; it is never populated from browser input. The named actor must
already have the exact `presence.get` permission in the router's configured cogent. An absent/denied
presence scope is displayed as unknown, not an empty set. This switch does not initialize presence,
enroll devices, provision permissions or borrow the router owner's actor. Include the attention and
all explicitly present coglets in the selected targets to display a complete presence snapshot.

The router atomically publishes `STATE_DIR/console.json`, mode 0600, once per second inside its existing
0700 state directory. It contains only selected registration/device bindings, fresh reported lifecycle
metadata, up to 128 retained admitted event observations (at most 64 per target), and authorized presence.
No event payloads, prompts, initial files, guest code, tickets, keys, or databases are exported. The
publisher never consumes or acknowledges events. It also exports payload-free numeric telemetry: per target
`usage.tokens_per_min` (provider-reported tokens in the trailing 60 s of this router process; `null` until a
provider usage sample is seen, `0` when idle) and top-level `process.cpu_pct` / `process.rss_bytes` for the
router process (Linux only; `null` when unmeasured, and `cpu_pct` is `null` on a session's first export). The event ring is a bounded best-effort observation
window, not a durable/full traffic archive; activity persists after the normal consumer acknowledges.
Identical batch retries do not create duplicate observations. A router restart starts a new session.

On the same trusted host, start:

```sh
python3 tools/console/server.py --live-export /absolute/router-state/console.json
```

Open the exact capability URL printed by the server. The fragment token is removed from browser
history before requests and sent only in the Authorization header. Never share that URL or publish this
personal loopback server as a multi-user service. Requests still require the exact loopback Host, no CORS
is enabled, and the CSP forbids third-party scripts/connections. The viewer accepts only a private,
owner-held regular export, refuses final symlinks and special files, caps it at 2 MiB, and rejects stale
exports after eight seconds. Failure clears details, topology and provenance, then retries. No SQLite
or WAL is opened by the viewer. If the optional publisher fails, the router can keep serving; its old
export ages out rather than masquerading as a live connection.

## Explicit manage log inspection

For log inspection, also select the existing production CLI and operator socket at startup:

```sh
python3 tools/console/server.py \
  --live-export /absolute/router-state/console.json \
  --coglet-cli /absolute/coglet/target/debug/coglet \
  --operator-socket /absolute/router-state/operator.sock
```

Select a coglet and click **Read log tail**. Each click invokes one bounded `coglet attach tail` with a
fresh operation ID; **Read next log tail** uses its exact decimal `next_offset`. The inspector labels
these bytes as a captured tail, not a continuously fresh log. Each response is at most 64 KiB and the
browser displays its last 2,048 characters. No automatic refresh, inspector opening, presence toggle,
or live metadata poll creates a management receipt. This matters: ADR-0047 retains permanent original
IDs/results and the shared operator admission table is finite. A full table refuses further reads;
the Console does not erase receipts, expand quotas, retry with new IDs, or weaken that contract.

The existing protected `observation` policy must enable `tail` for the exact device/target and explicit
observer actor, and both router and device must have the normal exact grants/delegation/read-path
permissions. See [ADR-0047](../../docs/adr/0047-local-operator-manage-observations.md). This UI does not
provision any of them. The existing CLI validates private socket ownership/permissions and the closed
receipt; the router's original-actor disclosure gate still owns authorization and revocation. Missing
or revoked authority fails closed and clears the inspector's captured bytes on the failed request.
The HTTP endpoint takes only a selected target and uint64 cursor, requires capability plus exact Origin,
and permits one non-queued inspection at a time. No browser-selected executable, path, endpoint,
actor/ticket, arbitrary manage method, write, pause, step, start, or patch is exposed.

## Interaction and limits

- Presence remains an independent overlay. Absence does not imply stopped/disconnected or remove traffic.
- Device connection and coglet lifecycle are separate: lifecycle is the actual authenticated health report,
  no older than 30 seconds; missing/stale health is unknown. A paused or faulted report shows that word on the
  coglet's card, tooltip, accessible text and interior view, and a faulted card is highlighted. The node's
  `status`, also in an exported topology, stays `unknown` for both; the full report is visible in State.
- Message signals pulse only for newly seen retained event identities, then become idle; polling the same
  snapshot does not perpetually animate it. World, traffic and runtime regions coexist and remain draggable.
- A poll redraws the inspector only when what it shows changes, so selected text stays until then.
- Reload source or Import JSON switches to offline design. **Follow live** returns to the authorized source.
  Late live/tail replies cannot overwrite newer offline work or another producer session. Imported/synthetic
  observations are never relabeled live. Export retains the ordinary topology/layout format, not authority.
- A device's surface sources are laid out in eight cells that do not overlap. Up to 32 step over those
  cells with part of each card visible; beyond that positions repeat (drag or search to reach one).
  The traffic view shows coglets and all devices' surfaces together, so cards can still overlap there.
- Coglet cards fill nine cells of their runtime view. Device cards fill eight cells of the world view
  and leave the bottom left one to the traffic card. Later cards step over those cells with part of
  each card visible. Each runtime starts at the first cell, so coglets of different devices can cover
  each other completely in the traffic view (open the device's runtime, or search).
- Within one producer session, a changed node set is applied in place. Open views, moved positions, zoom, pan,
  the search query, the inspector and captured log tails stay for the nodes that remain; those of vanished
  nodes are dropped. A surface or coglet that moves to another device is placed there as a new one. A new
  node whose place a remaining card covers takes another of the places the source sent for its device or runtime.
  A new default view opens only for a new node. A new session, a failed poll and leaving
  live mode clear the workspace. There is no historical archive recovery or automatic large-topology layout.

## Named acceptance

Python boundary regressions and the original offline suite:

```sh
python3 -m unittest discover -s tools/console/tests -v
```

Real `cogletd` + native Wasm + reference Kernel + encrypted iroh + protected local operator socket +
production CLI + Python HTTP + Chromium, explicitly selected (missing binaries/browser fail, never skip):

```sh
cargo build --locked -p coglet-runtime --bin cogletd --features device,native-engine
cargo build --locked -p coglet-hub --bin coglet-hub-build-validator
uv venv .venv-console
uv pip install --python .venv-console/bin/python playwright
.venv-console/bin/python -m playwright install --with-deps chromium
CONSOLE_PYTHON="$PWD/.venv-console/bin/python" cargo test --locked -p coglet-cli \
  --test operator console_actual_daemon_router_live_browser -- --ignored --exact --nocapture
```

The test deploys actual logging Wasm, exercises actual daemon restart/log continuity, then uses the real
publisher and browser. It checks payload-free event retention after ACK and retry deduplication, authorized
presence and revocation, native log bytes in the inspector, lossless cursor display, independent presence
toggle, idle flow expiry, disconnect clearing/recovery, offline generation fencing, and desktop/390px
captures. Five thousand automatic snapshots create **zero** operator receipts; only the explicit log click
creates one. It is an explicit acceptance command, not claimed as an ordinary automatically executed CI case.

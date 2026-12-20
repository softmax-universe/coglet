# Flightdeck UI

Read-only, framework-free ES modules for a Coglet inspector. This extracts the
product-neutral interaction patterns refined in CraftMax Flightdeck (#379, #381,
#382, #388, #390, #395, #397, #417, #421, #429), rather than importing its generated
script fragments or Minecraft runtime. No production dependencies, fetches,
EventSources, global IDs, raw HTML insertion, or command admission.

## Mount and update

Serve this directory as static files, link `styles.css`, then:

```js
import {createFlightdeck} from './index.mjs';
const inspector = createFlightdeck(document.querySelector('#inspector'), {
  storageKey: 'my-app.inspector', // independent layout namespace
});
inspector.update({
  scope: 'owner/helper/session',
  coglets: [{name: 'fast', health: 'healthy', internal: {inbox: [], outbox: []}}],
  edges: [{from: 'fast', to: 'slow'}],
  events: [],
  memory: {timeline: [], world: [], skills: [], profile: {requests: []}, updates: []},
  slow: {layers: [{id: 'L1', title: 'Policy', content: 'Observe only'}]},
  fast: {layers: []},
  work: [{id: 'goal', title: 'Observe', status: 'failed'}],
  factory: [{id: 'ticket', title: 'Improve observation', status: 'queued'}],
  messages: [{id: 'message-1', role: 'user', text: 'Observe the workspace'}],
  latency: [{id: 'turn-1', submit_to_ack_ms: 8, submit_to_first_reply_ms: 180}],
});
// On teardown:
inspector.destroy();
```

Open `example.html` using any static server (for example `python3 -m http.server
8080` from this directory) for an explicitly labeled sample, not a live runtime.

## Projection contract

`update` patches top-level fields. Present arrays replace snapshot collections;
`messages` and `latency` append/replace by stable `id` in independent last-100
rings. Messages retain complete text, not excerpts. Use stable IDs for replay and
streaming revisions. ID-less rows are distinct arrivals. `history()` returns a
detached copy; mutating it cannot alter the inspector.

Required invariant: a host changes `scope` before exposing a different owner,
helper, or session, and supplies only authorized/redacted projections. A scope
change clears every previous data field and both rings, even if the new snapshot
is empty. The module does not grant or verify authority. Never send secrets merely
because the UI is read-only: Copy JSON copies supplied data. Destroy on logout.
Only layout booleans and the selected memory tab go into localStorage, never data.

Suggested transport integration: mount once, normalize each SSE tick, call
`update`; close the app-owned EventSource on teardown. SSE is deliberately not
owned here so applications retain reconnect, origin, auth and cancellation policy.

- Coglets use `id` (or `name`), `health`/`status`, `calls`, `errors`, `p95_ms`, and
  `inbox`/`outbox` (or `internal.inbox`/`internal.outbox`) entries with `ms`/`error`.
  Unknown health is red, never fabricated green. Explicit edges name those IDs.
  Graph nodes support click, Enter and Space. Selection exposes a single-row
  inspector with inbox/outbox SVG sparklines and an expandable field view.
- Bus rows display `data.event.params`/`payload` unwrapped but Copy retains the
  original envelope. Object values render as labeled text, not raw JSON syntax.
- Memory has Timeline, World, Skills, Profile and Updates tabs. Values may be
  arrays of records or objects of named record arrays. Records use `id`/`name`,
  `title`/`summary`/`text`; other fields remain inspectable. Profile `requests`
  include `text`, `outcomes`, and `replies`. Skills collapse by default. Missing
  data says unavailable; an explicit empty array says no entries yet.
- Prompt panels always expose L1–L5; missing/unavailable layers are labeled, not
  inferred. The host chooses titles and supplies actual observed contents.
- Work and Factory are separate collections. Status is the source status, never
  inferred from terminal phases or child completion. Failed/refused goals stay red.
- Latency uses nonnegative finite observed stage values only. Footer Ack/Reply are
  the latest observed values; p50/p95 are nearest-rank first-reply percentiles over
  the last 100 turn records. Missing values stay `—`, not zero.
- Panel collapse and memory-tab selection persist by namespace across remounts;
  nested disclosure, focus identity, scroll, search visibility and query survive
  snapshot repaints. localStorage denial/quota failure is harmless. All copy
  controls use inline SVG and accessible labels; clipboard failure is explicit.

## CraftMax migration boundary

`fromCraftMax` in `craftmax.mjs` adapts existing sidecar overview/slow-loop data.
Pass an explicit owner/helper/server-session scope and any separately fetched
slow projection, complete message history, bus events and latency rows. It splits
factory-worker tasks from Work and does not convert failed goals into done.
Older concierge telemetry without five input layers stays unavailable rather than
inventing a prompt. Products can import this module from a pinned Coglet checkout
or serve its files unchanged; no copy of renderer code is needed. This Coglet PR
provides the shared module and migration adapter; it does not switch CraftMax's
existing product-specific deck or its Minecraft/build/voice panels.

## Tests

```sh
npm ci
npm test
npx playwright install chromium
npm run test:browser
```

Unit/DOM tests cover rings, replay, missing latency, percentiles, failures,
red/green graph state, payload/envelope copy parity, tabs, filtering, disclosure,
multiple instances, unavailable storage, scope clearing and text-only rendering.
The Chromium test exercises keyboard focus after inserting a preceding skill,
Enter-to-expand, repaint/search retention, localStorage reload, computed health
colors, single-row sparklines and the full 100-message DOM. Set
`FLIGHTDECK_SCREENSHOT` to an output PNG path to capture it. These tests run in the
required repository docs check; they do not contact a runtime or provider.

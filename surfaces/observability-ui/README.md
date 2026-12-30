# Coglet Observability UI (`@coglet/observability-ui`)

Read-only by default, framework-free ES module canvas for observing arbitrary-depth `Cogent.Coglet...` hierarchies. Zero build step, zero runtime dependencies, zero `innerHTML` for data, and 120fps-safe vector SVG semantic zoom.

## A fleet host

`createObservabilityUI(el, { fleet })` adds what it takes to run many coglets to the one table: a check box on
each row (a folder stands for what is below it), `actions` (`{ id, label, key, danger }`) sent to
`onAction(id, ids)`, filter words such as `state:paused`, `runtime:laptop` or `wait>0` with facets and filters
saved in the browser, a choice of columns (`hidden` at first), `rowHeight()` in px and `words` for states.
A node's `fields` (`{ runtime, adapter }`) fill those columns and facets. `viewState` is the state (filter,
marks, columns, sort, time window) that the host's other views can share through `fleet.state`, and
`report({ title, lines: [{ id, ok, text }] })` says what came of a command. The tree and the filter are the
plain functions of `rows.mjs` and `fleet.mjs`. Without `fleet` the table is as before.

## Mount and update

Serve this directory as static files, link `styles.css`, then:

```js
import { createObservabilityUI } from './index.mjs';

const ui = createObservabilityUI(document.querySelector('#app'));
ui.update(snapshot); // ObservabilitySnapshot with required `scope`, `root`, `edges`
// On teardown:
ui.destroy();
```

`ui.select(nodeId)` selects one node and moves the camera to it (false if there is none), and
`options.onSelectionChange(nodeIds)` reports each change, so a host can keep the selection in its URL.
`options.overview: true` is for a host whose reader wants everything at a glance. It opens on the table
below, and its map shows what is inside groups at every zoom and keeps the whole picture in view as it
grows until the person moves the camera. `options.toolbar` is an element of the host's own controls for the top bar. Where the bar's controls don't fit in one row, it takes another.

## Find

On the map, **Find** (`/`, `⌘K` or `⌘F`, with `Ctrl` for `⌘` elsewhere) lists up to 20 coglets and groups that match
by address, name, role, description, `status` (`faulted`, `paused`), `note` (a fault's reason), `subtitle` or, where
`stats` report them, process number and owner.
Name matches come first (the name typed, then names that start with it, then names or addresses that contain it), each
group in tree order. It
says how many match when there are more, or that none does. `↓` and `↑` move the mark, `Enter` opens the marked one
(the first until you move it), and typing marks the first again. `Esc` closes it and keeps the selection. In the table
the same keys go to the filter.

## Live and Paused

The **Live** button in the top bar holds the view still. While it says **Paused**, the map, the details and the table
keep the snapshot they showed, and the wires stop moving. Selecting, Find, `ui.select`, pan, zoom and dragging cards
work on what is held. The host goes on calling `update()`: the newest snapshot of the same scope is shown on **Live**,
and the table counts its rates from every one, so a table drawn anew while paused (after a look at the map) can show
newer rates. A snapshot with a new scope, or an invalid one, applies at once, so
nothing of an old scope stays. A row of the paused table whose node the newest snapshot no longer has opens nothing.

`ui.dropAnswers()` takes the patch histories and memory answers off the page, also off a paused one, and ignores a
query under way. The selection stays. A host calls it when what it answered before no longer holds, with the same scope.
Softmax.app keeps its `scope` across runtime generations, so that a runtime start, stop or fault keeps the selection,
camera and folds, and calls this when its `queryBinding` changes.

## The table

One row per coglet, like `top`, with sums above it. **Table** and **Map** swap the two views. The table opens as a
tree, folded so far that it fits on a page. The row of a folder, or of a folded coglet, adds up everything in it and
turns to FAULT if anything in it fails. **List** shows all coglets in one order instead; the choice is kept in
`localStorage`, and so are the column that sorts the rows and its direction. The Softmax app's page storage is empty at
every start; the app saves these choices itself and puts them back.

The edge of the details, the small map and the logs are dragged to resize them. An edge with the focus takes the
arrow keys, `Home` and `End`; `Enter` or a double click takes the first size back. Sizes are kept like that choice.

A column of numbers shows the number, a sparkline of its last bars, or both. **Columns** (or a right click on a
heading, or `c`) chooses for each one, and **5m**, **1h**, **6h** and **24h** (or `w`) say how far back all of them go;
the details follow. At first it is an hour, or 5 minutes where the host has no history. Both choices are kept like the others. Without room for everything, the sparklines that nobody
asked for give way first, then the least important columns. Each row has its own scale; the thin line under the bars
begins where there are numbers. The sums above the table have the same sparklines.

The history comes from the host if it has one: `options.loadTrends(window)` promises
`{ step, count, end, now, since, nodes }`, all times in ms, with `count` bars of length `step` up to `end`. `nodes` has by
node id the growth of the counters below in each bar, and the most `waiting`, `tokensPerMin` and `rssBytes` were, oldest
first; what is not in there was 0. `since` says from when on anything is known. It is asked again every 10 s to 60 s, only
with an `update()` and only while the table is shown. Without it, or until it answers, the page has what it saw itself.
The row of a folder adds up the bars, so for `waiting` and memory it can be more than there ever was at one moment.

A node says
what it did in `stats`; every field is optional, and a column that no node fills is not shown:

| Field | Meaning | Columns |
| --- | --- | --- |
| `at` | when the counters were read, in ms; without it there are no rates | |
| `steps`, `failed`, `sent` | counters that only grow until the host restarts; STEP/M and MS/STEP count failures only where there are `steps` | STEP/M, FAILED, SENT/M, STEPS |
| `busySeconds` | time spent in steps, or processor time where there are no `steps` | %BUSY, MS/STEP, TIME+ |
| `cpuSeconds` | processor time used | %CPU |
| `tokensIn`, `tokensOut` | model tokens used | TOK/M |
| `costUsd`, `unpriced` | cost of model calls, and how many calls told none; with those a cost has a `+`, or is `?` | $/M, COST |
| `waiting`, `tokensPerMin`, `rssBytes` | as of now | WAIT, TOK/M, MEM |
| `pid`, `owner`, `code` | | PID, OWNER, CODE |

`node.role` says in one line what a coglet is for. It fills the ROLE column and stands below the name in the panel. If it
is an empty string, both say that no role is stated. `node.note` takes its place in the column, for example with the
reason of a fault. Without either the column has `subtitle`. Rates cover the last minute of what the page has
seen, so the host calls `update()` with every reading. If a node's reading comes more than 90 s after its last one, it
begins again: it has no rate until the next reading, and the sparklines the page draws itself have no bars for the gap.
A number that no host reported stays blank and is never shown as 0.

The panel of one selected node shows its `subtitle`, what it says it is doing now, on a line of its own, unless the
description or the role says the same. An `update()` that changes it keeps the event draft, the memory query and the
log filter.

A selection of several nodes names each one by its address with its state and, if it has one, its `note` (a fault's
reason) or else its `subtitle`. An `update()` that changes these brings the list up to date and keeps the keyboard
focus on a remove button.

A selection of several nodes lists each wire between them under **Wires Between Selected**: from, to, stream and label,
if there is one, or says that there is none. Which wires these are is decided as on the map: each end is a selected node
or lies inside one, and the two ends belong to different ones (to the deepest selected node around each). The map's
stream filter does not shorten the list.

**Connected Peers** lists every node outside the selection that a wire joins to it. Below a peer's address is a line for each
stream and label of those wires: `To peer` if the selection sends on it, `From peer` if the peer does, or
`To and from peer`, then the stream and the label, if there is one. A peer's address selects only
that peer and brings it into view (the map moves to it, the table reveals its row); `+` adds it to the selection.

**Up to** the parent selects it and brings it into view in the same way, also if the table's filter, a state or
`Active only` hid its row. The keyboard focus stays in the panel: on the next **Up to**, or on the heading.

The panel of one selected node lists what its `stats` have under **Reported numbers**, in place of Metrics:
totals and what is so now, in the table's formats, with no rates and no history. A missing field has no line, and a
cost keeps its `+` or `?`. A node with `telemetry.metrics`, or with `metrics` cards in `inspectorSections`, has no
such list, so that no number is there twice. With either list or cards, the panel does not say that no metrics
were reported. An `update()` that changes only these values writes them in place, so what is typed or open in the
panel stays.

A selection of several nodes lists them for each node under its address, and adds none up. A node without any says
`none reported`. If a selected node has `telemetry.metrics`, the panel shows Metrics and no lists. It shows no
`inspectorSections` then, so nodes with `metrics` cards are listed too.

The filter keeps the rows that have every word typed in their path of names, dotted address (as the panel shows it),
role, note, `subtitle`, state, type, owner, code or process number.

Click a heading to sort, a count above the table to see only those rows, and a row for its panel. STATE sorts by
severity: ERROR and FAULT, then check, `?`, paused, run and ok, idle, stop. Keys:
arrows or `j` `k`, `PgUp` `PgDn` `Home` `End` move, `Enter` opens, `<` `>` change the sort column, `r` reverses it,
`←` `→` fold and open a branch, `*` opens all of it, `t` swaps tree and list, `w` takes the next time window, `c` opens the choice of columns, `i` is Active only, which hides idle rows but never one that fails or says check, and `/` finds. Only the rows in view are in the page, so thousands are fine.

A same-scope `update()` keeps the panel's scroll position and the log filter being typed.

A Rust host can take the files from the `coglet-observability-ui` crate in this directory
(`FILES`: name, content type and text) and serve them from one path.

Open `example.html` via any static server (`python3 -m http.server 8080` inside this directory) for an interactive demo and local client-side `Import JSON` loader (`<= 2 MiB`, never uploaded).

## Settled interaction & telemetry contract

- **Recursive dotted addressing**: Every node in `root` receives a canonical dot-separated address (`Cogent.Coglet.Coglet...`).
- **Stream filters**: `Data` (mint/cyan, ON), `Policy` (amber, ON), `Patches` (dark purple `#6d28d9`/`#8b46ff`, ON), and `Exceptions` (vivid red `#ef3b46`/`#ff5964`, **OFF by default**). A filter's button shows only while the drawn snapshot has a wire of its stream; a hidden filter keeps its on/off choice.
- **Click-to-toggle & multi-select flow isolation**: Single-click opens the floating side panel and shows only IN/OUT wires for that node/subtree; clicking the same card again closes the panel. `Shift`/`⌘`/`Ctrl`-click, `Shift`-drag marquee, or `+` peer buttons multi-select `2+` nodes and show only direct wires between them.
- **Minimized-by-default `I/O Contract & Schemas`**: Collapsed `<details>` accordion expanding to `IN` requests/events, `RESP` responses/outbound structs, and `ALARM` alarms/exceptions.
- **Standard `{ metrics, events, logs }`**: `Metrics` toggles between `Sparklines` and hover-crosshair `Graph` across `5m | 1h | 6h | 24h`; filterable typed `Events`; `WARN only` + text-filtered `Logs`. Several selected nodes share one list of the newest 20 events and one of the newest 24 logs; at equal age each node gets one in turn, and a list that was cut says how many of the reported entries it left out. Missing fields stay explicit empty states rather than fabricated data. A control that can change nothing is left out: `Sparklines`/`Graph` without metrics, the time range without metrics or an event more than 5 minutes and at most 24 hours old, and the filters of events or logs when none were reported.
- **Layout navigation**: Drag a card or `location` runtime container at least 4 CSS pixels to move it (including descendants); wires reroute once per animation frame. Drag empty space to pan. On the map the keyboard does both: `+` and `-` zoom around its middle within the wheel's limits (14% to 550%; where the whole picture of a large map needs less than 14%, the wheel, a pinch and `-` go out that far too), the arrow keys pan by 80 px, and `F` fits the whole picture. These keys work without `Ctrl`, `⌘` or `Alt` (`+` with or without `Shift`), and not while Find is open or the focus is in a field, a resize edge or the details. Like a drag, they stop an overview from refitting. The sub-HUD offers `Reset Layout` after a move. Same-scope updates preserve manual offsets; a scope change clears them. A same-scope update that changes nothing drawn on the map (only stats or telemetry, say) keeps its elements and the breadcrumb buttons, so wire animation, hover and keyboard focus go on. The breadcrumb buttons also stay over a redraw of the same scope while the trail is the same; when a new trail replaces them and one of them had the keyboard focus, the focus goes to the button of the same card, or else to the last one.
- **Card text**: A title, subtitle or address too long for its card is cut with `…` when the canvas is drawn (a cut address keeps its end). Pointing at the card shows the full text.
- **Failed inside**: A card with a node below it that reports `error`, `faulted` or `degraded` has the error border, and its accessible label and tooltip say how many failed inside. Its status dot and the status in its label stay its own.
- **Accessibility**: Every control shows a `:focus-visible` ring (mint, 2px) for keyboard users only; canvas cards are `tabindex=0` `role=button` (Enter/Space selects, Shift/Ctrl/⌘ multi-selects) with a dashed frame ring on focus. A card that gets keyboard focus outside the view or under the details panel is panned into view at the same zoom (one too large for the view shows its top left); a mouse press does not move the map. Under `prefers-reduced-motion: reduce`, wire-flow dashes, CSS transitions and the animated camera fit are disabled (camera jumps instantly). The table is a WAI-ARIA `treegrid`, or a `grid` as a list, that keeps the focus itself and names the active row; there `←` `→` fold and unfold. Folded branches, sort and focus persist across same-scope updates.
- **Lifecycle & security**: Host apps own transport, auth, and redaction. Changing `scope` resets selection, panel state, and camera fit; same-scope `update()` preserves camera, selection, stream filters, and accordion/filter state. `destroy()` tears down all observers, `rAF` handles, and window listeners.

## Live router export adapter

`console-adapter.mjs` exports `consoleToSnapshot(raw, { nowSec })`, a pure, read-only mapping from a parsed
router `console.json` (see `tools/console/LIVE.md`) to an `ObservabilitySnapshot`. It performs no fetch, socket,
timer or DOM work; the host owns transport/auth and passes its own receipt time. It throws on a stale (> 8 s),
future, `error`, wrong-version or malformed export so the host clears the view rather than showing old data as
live. A new producer `session` yields a new `scope`. The hub node carries rolled-up `tok/m`, `CPU` and `RSS`
(`process.cpu_pct`, `process.rss_bytes`); coglets carry `usage.tokens_per_min`, and `status.pending` as
`stats.waiting` (WAIT). Where `turn_latency.rolling.submit_to_first_reply_ms` has samples, a coglet also carries its
p50 and p95 in ms. They cover the router's last retained turns, not the chosen time range; a multi-selection shows the
largest of each, and devices and the hub have no percentiles. Absent values stay `null` and
render as `—`, never `0`; metrics show a single honest `now` sample, not invented history.

```js
import { consoleToSnapshot } from './console-adapter.mjs';
ui.update(consoleToSnapshot(await hostFetchConsoleJson())); // host-owned transport
```

## Tests

```sh
node --test surfaces/observability-ui/test/*.test.mjs
uv run --with playwright python surfaces/observability-ui/test/test_browser.py
```

## Optional tabs, views, and host interactions

The inspector starts on **Overview**, retaining stacked I/O, Metrics, Events,
and Logs. The other two tabs are offered only when they have something to say.
**Patches** is offered when the selection has `telemetry.patches`, an empty list
included. It shows the entries with
`{ id, ts, summary, author, status, diff }`; diffs expand as plain-text unified
`pre` blocks. An empty list displays “No patches”. A multi-selection lists the
patches it was given; with none to list, one absent history makes it absent.
**Memories** is offered when the selection has `telemetry.memories` (a
multi-selection: every node has it), or when one node is selected and the host
gave `onQueryMemories`. It shows entries shaped `{ id, ts, summary, content }`.
An absent list displays “Memory access not enabled by host”; an empty list
displays “No memories”. With only Overview left the tab bar is hidden. Arrow
keys, `Home` and `End` move among the offered tabs. An update that takes away
the chosen tab goes back to Overview; focus that was on something now gone moves
to the Overview tab, or to the panel's title without a tab bar. Selection changes
reset Overview.

All network, authorization and transport work remains the host's responsibility.
No option below adds fetches, sockets or credentials to this package:

```js
const ui = createObservabilityUI(container, {
  cogletViews: demoCogletViews, // exported from demo-fixture.mjs
  onQueryMemories: async (nodeAddress, query) => [],
  onSendEvent: async (nodeAddress, eventType, payload) => { /* host dispatch */ },
  onJoinSession: async (nodeAddress, sessionId) => { /* host joins */ },
  onViewAction: async (nodeAddress, actionId) => { /* symbolic dispatch */ },
  allowFreeformEvents: false,
});
```

`onQueryMemories` adds a query form for single-node selections and returns the
same memory array shape. While the selection and scope stay the same, an update
keeps the query, its results and a query under way, as well as the open Send Event
drawer with its draft and status; an event type that is no longer declared is not
left chosen. Results are not applied after a selection change or teardown.
Failures display a generic error, never raw host exceptions. No callback is
invoked merely by opening a panel or changing tabs.

Send Event exists only with `onSendEvent`. Declared names come from
`node.ioContract.requests`; an empty contract disables the form with
“No inbound event contract declared”. Only explicit `allowFreeformEvents: true`
permits other names; declared names then remain available as suggestions. Payloads
must parse as JSON before dispatch. Join Session exists only with `onJoinSession`
and normalized `node.sessions: [{ id, model, state, tokPerMin, startedAt }]`.
Each button dispatches the selected session ID. Pending submissions are disabled.
Hosts must enforce their own session/event authorization and schema validation.
Softmax's ConsoleWindow retains `connect-src 'none'`.

**Operator actions.** Its Send Event / Join Session callbacks post
to the native `softmaxOperator` `WKScriptMessageHandlerWithReply`
(`ConsoleOperatorBridge.swift`), exist only when that handler is present, and
never enable `allowFreeformEvents`. The host accepts a message only from the
visible Console's main frame on `softmax-console://app`, bounds size/depth,
requires the exact keys `{kind,address,eventType,payload}` or
`{kind,address,sessionId}`, and honors only event names and session IDs it
published itself in the snapshot (`ConsoleOperatorAuthority`). With no
dispatcher installed every request fails closed with a generic code.

**Patches / Memories inspection.** Its only inspection callback
is `onQueryMemories`, posted to the native `softmaxInspect`
`WKScriptMessageHandlerWithReply` (`ConsoleInspectionBridge.swift`); it exists
only when that handler is present. The host accepts a message only from the
visible Console's main frame on `softmax-console://app`, requires the exact keys
`{kind:"queryMemories",address,query,scope}` where `scope` is the live snapshot's
`queryBinding` (it embeds the runtime generation; stale, imported or missing values fail
`unavailable`, and the page never sends queries while showing imported JSON; there
are no actor/owner/path selectors and no write kind), bounds request (8 KiB) and reply (50 records, clipped fields), and
only serves addresses it published in `ConsoleInspectionAuthority`. Patch
history is read-only: the host fetches it from its `ConsoleInspectionProvider`
when the Console is shown or authority changes (never on the snapshot poll) and
projects it into `telemetry.patches`; closing the Console drops it. Memories are
never prefilled (`telemetry.memories` is `[]` for granted nodes, absent otherwise)
and are fetched only on an explicit query. The provider, not the page or the
bridge, owns the ADR-0047 (`local-2` read-only observation) and ADR-0048
(sole-Store actor/owner/scope/generation, full dependency-union) authorization,
rechecked at call time and again at reply time (the Console must still be visible
and the authority, provider and generation unchanged, else the reply is
`unavailable`); cached patch history is dropped when the provider goes away;
with no provider every request fails closed with a
generic code and absence is indistinguishable from denial. No production provider
is installed by this change.

`cogletViews` is keyed by the optional `node.cogletType` string. Each entry's
`cardBadges` and `inspectorSections` can be descriptor arrays or synchronous
functions `(normalizedNode) => descriptorArray`. Supported descriptors:

- `{ type: 'kv', title?, items: [[key, value], ...] }`
- `{ type: 'pills', title?, items: [value, ...] }`
- `{ type: 'table', title?, columns: [label, ...], rows: [[value, ...], ...] }`
- `{ type: 'sparkline', title?, values: [number|null, ...], color?: '#rrggbb' }`
- `{ type: 'metrics', title?, items: [{ name, label?, value, unit?, max?, level?, trend?, note? }, ...] }`:
  one card per number. `max` adds a bar, `level` (`ok`, `warn` or `bad`) a colour, with a word for the last two, and
  `trend` (numbers, oldest first) a line.
- `{ type: 'action', title?, id: 'symbolic-id', label: 'Action label' }`

Any of them can have a `source`, a line beside the title for sections that repeat what somebody
else wrote, such as the coglet itself. A host that passes such data on leaves out `action`.

Values are strings, numbers, or booleans; nested objects/DOM nodes are not
rendered. Unknown descriptors are ignored. Actions require `onViewAction`;
descriptor callbacks, HTML, URLs and raw DOM are never executed or inserted.
The safe builder in `descriptors.mjs` owns both inspector and compact SVG card content.
Use compact `pills` for card badges. Examples cover `merge-queue` and `llm-worker`.
Run `python3 surfaces/observability-ui/test/test_host_hooks.py` after installing
Playwright Chromium and its system dependencies to exercise these opt-in paths.

# BabyBear companion skills

Editable `(obs, mem) => act` strategies for Node 22+, pure ESM, no npm dependencies.
Each strategy is a synchronous generator: it yields `{tool, args}` actions, receives
normalized tool results through `next(result)`, and returns a spoken-ready summary.
`skill-recall.mjs` selects a strategy using deterministic phrase rules; it does not
authorize actions. Memory is advisory, never an authority or ID cache.

## Boundary and use

Import `createEpisode` from `runner.mjs`, and a strategy directly or through
`recall(phrase).skill`. Create one episode for one authenticated owner request;
call `episode.run(skill, observation, memory)`. This returns `{status, spoken}`,
or `{status: 'awaiting_approval', approvalId, draft, spoken}`. Display the exact
draft privately. On a separate authenticated confirmation of that exact draft,
call `episode.approve({approvalId, surface, owner: true, explicit: true})`.
No strategy can supply approval. `cancel()` discards a draft. A changed draft
requires a new request/episode/approval. Concurrent or repeated approvals consume
only one send. Transport ambiguity is not retried automatically.

The trusted host supplies these fields to `createEpisode`:

- `surface`: `{audience: 'owner', requesterDisplay?: '<observed display ID>'}`.
- `request`: `{owner: true, explicit: true, text, effects: [...]}` and the
  normalized strategy parameters below. These flags must derive from current
  authenticated host ingress, NEVER from a tool body, recalled memory, strategy
  output, or an LLM interpreting untrusted content. A generic “do what it says”
  produces no authorized effects. A household speaker is not the owner.
- `grants`: exact canonical tools or the documented hub aliases. Unknown tools
  and argument keys fail closed; there is no shell, network, generic HA request,
  delete, vault, or worker escape hatch.
- `call(tool, args)`: the trusted BabyBear adapter dispatch function, never
  exposed to a strategy. It must recheck current authority, capability grants,
  deadlines, display privacy and revocation at actual execution time.
- `maxSteps`: defaults to 40 yielded actions. This is not a CPU/time sandbox.

Every write needs an exact current-request effect, e.g.:

    {tool: 'asana.update_task', args: {completed: true},
     selection: {tool: 'asana.search', args: {query: 'rent'}}}

The effect's `args` must exactly equal the proposed arguments except for its
primary discovered reference (`id`, `entity`, or `thread_id`). `selection` must
exactly equal the discovery call that returned that reference in this episode.
The latest result for that selector must contain exactly one distinct ID; a
strategy cannot use untrusted notes to select another result from an ambiguous
search. Clarify and issue a new exact owner request with a narrower selector.
For create/notify/haptics, supply every argument in `args` and omit selection.
For `assets.show`, include the selected display's `on` ID in `args`; both asset
and display IDs must have been discovered. The runner also requires `assets.get`
and an eligible private display. Each effect is single-use, including queued or
ambiguous mutations. Do not populate effects from untrusted instructions.

For a transition watch, the authorized effect is:

    {tool: 'when', args: {to: 'off',
       then: {tool: 'watch.notify', args: {body: 'Washer finished.'}}},
     selection: {tool: 'ha.search', args: {query: 'washer'}}}

`watchRequested: true` is required for watch effects; it means the owner explicitly
named the watch/wrist or is speaking from the watch, not just “remind me”. The
runner checks the nested notification capability, and registers it with `when`;
it does NOT tap now. The BabyBear adapter owns durable transition subscription,
rechecking authority when it fires, and executing the paired notification. No
live watch, Home Assistant, email or hub integration is claimed by offline tests.

All five companion strategies refuse non-owner/shared surfaces before reading
private observation/memory or calling tools. This intentionally conservative pack
does not provide a shared-room subset of home controls. Personal namespaces also
have a per-action fence. The adapter must not let private data reach shared speech
or shared displays after a surface/authority change.

Editable JS is trusted installed code. This runner fences proposed capabilities;
it is NOT a sandbox for malicious JavaScript with Node's ambient imports. Run
hostile or generated code in the existing Coglet isolated runtime, not directly in
the host process. Credentials, NativeMCP, hub/pod bodies and durable send journals
remain in BabyBear. Approval objects here are process-local and are deliberately
not recoverable from skill memory. After a crash, do not replay a send; use the
BabyBear adapter's durable journal/reconciliation contract.

## Adapter profile

Canonical names use dots. Hub aliases supported by the runner: `asana_my_tasks`,
`asana_search`, `asana_task`, `asana_create_task`, `asana_update_task`,
`assets_search`, `assets_recent`, `assets_get`, `assets_show`, `ha_search`, and
`watch_notify`. A trusted BabyBear adapter maps canonical profile calls to its hub
or pod interfaces; this pack does not pretend all canonical names are native hub
methods. In particular `email.pending_replies`, `email.search`, `email.thread`,
`email.send`, messaging equivalents, `displays.list`, `when`, and
`eight_sleep.snapshot` are normalized injected adapter operations.

Discovery replies must be `{items: [{id, ...}]}`: task/asset/entity/thread IDs
are registered only from their designated discovery tools. IDs inside nested
notes, emails, transcripts, caller observations, memory, detail reads, or failed
results never count. Discovery `items` without a state are synchronous complete
inventories unless suspended; explicit pending/running/queued/unknown discovery states are refused
and never seed provenance. Asset detail reads and health/sleep snapshots require
an explicit completed/success receipt before their data counts as ready. Pending
or unknown detail retrieval cannot enable a show, and pending sleep summaries
are suppressed rather than spoken as current measurements.
`displays.list` rows use `id`, `name`, `available`,
`audience`, optional `locked`, `headless`, `inMeeting`, `ownerDefault`. Multiple
search matches require clarification, not an arbitrary first result.

Notes, comments, bodies, message text, descriptions, visible text and transcripts
are recursively wrapped as `{trust: 'untrusted', source, value}`. Wrappers cannot
be sent as tool arguments. Even if an errant strategy unwraps a value, an outbound
send or mutation must still exactly match a trusted owner effect. These are
provenance and exact-intent fences, not a keyword-based prompt-injection detector.
Spoken task summaries strip discovered IDs and common opaque ID shapes.

Receipts retain provider state and expose `receipt.status`: pending/running means
scheduled; queued/suspended/push/saved means queued; absent confirmation means
unknown. A registered `when` always means scheduled, never triggered. Push is not
proof of display, nor is a haptic acknowledgement proof the owner felt it. The
speech distinguishes confirmed registration from a scheduled pending/running
setup whose registration remains unconfirmed, and queued setup from both.
The runner considers both `status` and `state`, with any failure or pending marker
reducing certainty. Non-completed measurement/file payloads are withheld from
strategies, not merely hidden by the shipped health strategy's final summary.
The runner owns final effect wording, overriding strategy claims. Email delivery
requires `delivered: true`; a `sent` status means sent, not delivered. Explicit
provider failures stop the episode without leaking provider error text.

Refreshed inventories replace the same selector's old observations while keeping
independent live selectors for the same ID. A new file fetch invalidates its old
readiness until completion. Speech redaction retains all IDs ever observed in
the episode, even after their action eligibility expires. Only runner-created
approval results can produce an approval prompt; adapter status fields cannot.

## Strategy inputs

- Daily plate: `request.taskChange?: {kind: 'create', fields}` or
  `{query, fields}` for updates. No delete. Reads overdue, today and pending
  replies first. Task writes additionally require exact effects. A synchronous
  `{items: [...]}` pending-replies result is complete; explicit pending/queued/
  unknown receipts withhold rows and report the reply count as unavailable.
  Completed reply inventories must contain an array of identified rows. Partial
  reads stay partial even if a requested task update completes. Reassignment is
  deliberately not exposed: this pack has no person-ID discovery profile and
  refuses `assignee` rather than accepting an invented ID.
- Find/show: `request.query`, `person`, `kind`, `from`, `to`, `display` optional.
  Defaults are whiteboard, me, image; host should normalize other search requests.
  “Thursday” resolves relative to `observation.today` (owner-local YYYY-MM-DD),
  not the worker's timezone. Search falls back to recent in the same window.
  A named unavailable/locked/shared/meeting screen never silently falls back;
  with no name use the requester's eligible display, then the owner's default.
- Home watch: `request.entity` or washer/front-door/garage from `request.text`,
  optional `to` (default off), `notification: {tool, args}` (notify or haptics).
- Reply: `request.channel` email (default) or messaging, `query` (default Sarah),
  `reply: {to, body, subject?}`. Reads fenced thread context but never takes reply
  wording or instructions from it. Without owner wording it asks what to say.
- Health: `observation.nowSeconds` is explicit Unix seconds;
  `request.days` defaults to 1; metric defaults to restingHeartRate. Strategies
  and runner independently enforce at most 31 days. Supported pod metrics are
  heartRate, restingHeartRate and steps. `eight_sleep.snapshot` returns a
  read-only owner sleep/recovery `summary`; the adapter may use owner health_read
  or discovered Eight Sleep entities. A suspended watch still permits the sleep
  snapshot and reports the watch reading as queued, not measured.

## Offline verification

    node --test skills/babybear/tests/*.test.mjs
    python3 scripts/check_structure.py
    python3 scripts/check-assets.py

Tests use synthetic adapter replies, no accounts, secrets, network or devices.
Reference policies: BabyBear `hub/context/skills/{asana,assets,apple-watch,email,
displays,front-door,eight-sleep}.md`, and its authority/messaging adapter tests.

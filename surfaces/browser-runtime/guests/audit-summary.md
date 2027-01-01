# Parent audit reports

The canonical parent is `cogent.rs`, built by `../build.sh` with the `cogent`
feature into `cogent.wasm` (`manifests.json`). This control does not call a model,
create a conversation turn, collect telemetry, or generate a healthy baseline.
It carries a measured report from an already authorized owner/observer face.

## Prerequisites

The stored parent needs the new Wasm and its existing `/code/settings.json`;
the stored child needs the `coglet-cogent-opt` summary receiver. Source changes
alone update neither stored revision. The authorized installer retains delivery
responsibility. Nothing here deploys, restarts, changes ACLs or grants routing.
The existing host must authenticate `router.message`, admit `cogent.ask` from
the requesting face, and allow parent `router.send` to its existing child and
back to the face. Do not add a forwarding endpoint or synthesize direct events.

In the parent's settings, keep existing helpers and add the bounded control
configuration (synthetic paths only):

```json
{"helpers":{"/user/example/cogent/main/cogent-opt":"Optimizer"},"audit_summary":{"owner":"/user/example/cogent/main","target":"/user/example/cogent/main/cogent-opt","observers":["/user/example/runtimes/one/babybear"]}}
```

`owner` is the actual parent path, never a request field. `target` must be exactly
`owner + /cogent-opt` and already configured as a helper. At most eight exact
observer paths can invoke control; helper senders cannot. This narrows existing
host authorization, never expands it. The child settings must retain that exact
parent and existing `may_observe` rules. A mismatched parent deployment cannot
assert another parent's authority: host routing supplies its real sender path
and the consumer checks owner against its configured parent.

## Permitted invocation and response

From the existing authenticated face, send **kind `cogent.ask`** to the parent,
with this closed body, not natural-language `ask`, page content or helper text:

```json
{"number":1,"audit_report":{"measured_turns":4,"covered_sources":1,"unavailable_metrics":["turn_age","prompt_bytes","model_rounds","reply_class","heard_shape","cogent_sync"],"patches_verified":0,"patches_unverified":1,"scheduled_receipts":0}}
```

All counts must be measured by the authorized reporter, not guessed by the
parent. Zero means a measured zero, not missing data. If a required count is
unavailable, do not submit a report. The six optional metric categories above
are explicitly unavailable when not measured; no raw text or logs are accepted.
Reports are at most 4096 bytes, turns u32 and other counts u16; unknown fields,
unknown/duplicate unavailable categories and negative/overflow counts fail
closed. `number` is an increasing u64 request high-water mark per configured
face, persisted across restart (no request-counter resets). The parent assigns
a separate durable monotonically increasing `seq`, never caller-supplied.

The parent sends `cogent_opt.audit_summary` with the report plus bound `owner`
and `seq`. It waits for the real send outcome before replying `cogent.answer`
with `{"number":1,"audit_summary":{"seq":1,"status":"sent"}}`, or `failed`
for rejected/failed delivery, or `unknown` for an unrecognized outcome. `sent`
means routing accepted, **not** that metrics were independently verified or
that the child processed the report. One send may be pending at a time; another
request receives `busy` without consuming its request number. Replays at/below
the face's high-water mark and malformed/unauthorized controls are ignored.
There is no automatic retry. A lost/unsettled outcome stays pending rather than
risk a duplicate send. Corrupt saved state fails closed, never resets sequences.

## Durable authenticated invocation

For reconnect/restart-safe reporting use the existing stored observer identity
and state via [stored-audit.md](stored-audit.md). The browser client below is
connection-local: its runtime path and data do not survive disconnect. It is
not a durable observer, even if a runtime is given a stable name.

## First-party browser face client

Build inputs are this repository's `surfaces/browser-runtime/build.sh` (builds
`babybear.wasm`, `cogent.wasm`, the core and web assets) and the optimizer guest
`cargo build --locked --release --target wasm32-wasip1 -p coglet-cogent-opt`.
The serialized authorized installer must qualify and deliver those revisions;
this source change installs nothing and establishes no permission. The existing
face must already be admitted by the host and listed in the parent's observer
configuration above. Its stored `/code/settings.json` must contain
`{"cogent":"/user/example/cogent/main"}`. This is the only control destination;
client arguments cannot select a target, kind, payload envelope or sender.
Preserve `/data/talk.json` and `/data/face-audit.json` across restarts. Never
reset a counter on an existing face identity; an installer replacing that
identity must separately qualify its parent high-water/admission relationship.

In trusted code on the connected, top-level, same-origin first-party account
page containing exactly one face with stored `settings.cogent`, use the existing runtime module:

```js
import { submitAuditReport, watch } from '/runtime/js/coglet-runtime.js';
const unwatch = watch(event => {
  if (event.event === 'audit-report') console.info(event.status);
});
await submitAuditReport({
  measured_turns: 4, covered_sources: 1,
  unavailable_metrics: ['turn_age', 'prompt_bytes', 'model_rounds',
    'reply_class', 'heard_shape', 'cogent_sync'],
  patches_verified: 0, patches_unverified: 1, scheduled_receipts: 0
});
```

These are synthetic example measurements, not a baseline to reuse. Supply all
five counts from actual measurements. If any count is unavailable, refuse
locally instead of calling the API. The guest validates the same closed report
bounds as the parent. The Worker rechecks the existing `/v1/connect` account
session before delivery. Framed/external pages, visitors, generic emits and
development deliver commands cannot use the reserved `babybear-audit` submit
target. There is no postMessage, page action, helper or natural-language hook.
Same-origin first-party JavaScript remains trusted, as with the existing runtime.
No new host catalog, ACL or forwarding endpoint is introduced.

The Promise reports **local admission only**, not routing. The separate
`audit-report` status stream carries `number`, actual face action `routing`
(`pending`, `sent`, `failed`, `unknown`) and nullable parent `audit_summary`.
Only the configured parent's correlated `cogent.answer` can fill the latter.
An outstanding/unknown send blocks another report; neither timeout nor restart
replays it. Parent `busy` is a separate response, not a routing failure. Audit
renders never enter the speech bubble, history, model or native-turn telemetry.
The face uses the existing durable request counter while retaining the open
conversation's own request number, so a control cannot steal its answer.

Both routing `sent` and parent summary `sent` are weaker than optimizer
acceptance: independently read `summary_cursor` and `recent_journal` below.
The existing serialized installer must independently prove a live admitted face;
local proofs and this client API do not qualify that prerequisite.

## Readback and local proof

Read the child's existing `/data/state.json` through its authorized manage/read
surface: `state.native.summary_cursor` and `state.recent_journal` contain the
accepted `audit_summary`. The same scrubbed `GrowthEntry` goes through
`journal::record` into runtime logs. Confirm readback separately even after a
`sent` response. Counts do not mutate observations, patch state or scheduling.

Synthetic-only tests:

- `cargo test --locked --manifest-path surfaces/browser-runtime/guests/Cargo.toml --features cogent`
- `scripts/ci/cargo-test --locked -p coglet-kinds --test audit_parent_runtime`
- `cargo test --locked -p coglet-cogent-opt`

The native runtime test builds both genuine guests, routes emitted actions with
host-derived sender identity, reopens committed files and replays WALs. Guest
fixtures also cover rejected send settlement and closed bounds. These are local
proofs, not evidence of live execution or deployment.

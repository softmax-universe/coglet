# Durable stored audit observer

Browser runtime registration is connection-scoped. Launch copies code, **not
stored data**, and disconnect removes the session coglets. Supplying a stable
runtime name therefore cannot preserve the request counter. Do not list a
transient face as a durable observer or restore a counter from tab storage.

Use the existing authenticated stored-coglet event surface instead. The
`audit_observer` build is an audit-only entry point reusing `face_audit`'s closed
report, durable request counter and pending/outcome handling. It never enters
conversation/model/page rendering. Its own stored path is the authenticated
`router.send` sender, not a field supplied by the client. The parent receiver
and child summary schema are unchanged.

## Build and installer prerequisites

On a disposable Linux builder:

```sh
surfaces/browser-runtime/build.sh
cargo build --locked --release --target wasm32-wasip1 -p coglet-cogent-opt
```

`build/audit_observer.wasm` under `surfaces/browser-runtime/` is the canonicalized
observer. For a guest-only build use `cargo rustc --locked --release --lib
--target wasm32-wasip1 --manifest-path surfaces/browser-runtime/guests/Cargo.toml
--features audit_observer -- -C link-arg=--max-memory=16777216`, then canonicalize
with the existing core `r3` example as build.sh does. Do not combine guest features.

The serialized authorized installer must already have authority to update a
**stored** observer at, for example, `/user/example/audit-observer`, outside
`/runtimes/`. This PR grants no admission or installation authority. Retain its
identity, all `/data`, WAL and pending actions across updates/restarts; never
re-create it under an old path with empty data. No browser launch/place operation.

Use `audit-observer.manifest.json` as the observer manifest and install
`audit-observer.page.catalog.json` at `/code/catalogs/page.json`. This is an
event-only catalog for existing `page.submit`; it adds no adapter or action.
The manifest template omits the host-assigned `id`; the installer must retain
the stored coglet's existing id and normal required manifest defaults.
Set its `/code/settings.json` to `{"cogent":"/user/example/cogent/main"}`.
Only `router.send` is an action. Existing routing must already admit this exact
observer to the parent and the parent's answer back. Keep the parent/child
builds and configuration described in [audit-summary.md](audit-summary.md),
listing this exact stored observer in `audit_summary.observers` (max eight),
not a namespace or the caller's claimed identity. Retain existing helper,
parent binding, child observation rules and route targets. Do not widen ACLs.

## Invocation using existing authority

The caller needs existing authenticated `SendEvent` on this stored observer
and `Manage` for private state readback, plus the existing REST authentication
requirements (not merely the public browser account cookie). An existing
Access-authenticated operator HTTP client or existing scoped local credential
may be supplied; this API does not log in, mint credentials, install a broker,
or create a new public endpoint. An account-only page without this authority
cannot invoke the durable route. No new login or ACL is part of this change.

```js
import { submitStoredAuditReport } from './web/js/stored-audit.js';
// request is the operator's existing authenticated fetch-compatible client.
const admitted = await submitStoredAuditReport(request,
  '/user/example/audit-observer', measuredReport);
```

`measuredReport` is the exact six-field measured report in audit-summary.md;
missing/unknown counts refuse before HTTP. The client reads
`GET /v1/coglets/user/example/audit-observer:state`, then posts once to the same
path with `:event`, using the existing closed event envelope:

```json
{"kind":"page.submit","payload":{"target":"babybear-audit","text":"{\"expected_number\":1,\"audit_report\":{\"measured_turns\":4,\"covered_sources\":1,\"unavailable_metrics\":[],\"patches_verified\":0,\"patches_unverified\":1,\"scheduled_receipts\":0}}"},"wait":"committed"}
```

Numbers above are synthetic, not a baseline. `expected_number` is a u64 compare
and reserve against the stored counter + 1, checked inside the serialized guest
step. It is not caller identity. Two concurrent tabs reading the same counter
cannot both reserve it; a held/replayed control cannot become a new report after
completion. A stale control is silently refused, never automatically rebased or
retried. Reconnect uses the same stored path/data and fresh authorized readback.
The ordinary browser body remains unchanged and rejects `expected_number`.

HTTP acceptance/commit says nothing about report acceptance. Inspect
`/data/face-audit.json` through existing `:state` readback: `number`, `routing`,
and nullable `summary` retain the genuine outcome. Read `/data/talk.json` for
the durable `asked` high-water mark. Unknown/pending delivery blocks new sends;
never reset files, replay events, or retry a lost POST. A known refused send may
be followed by a newly measured control with the next number. Client u64 handling
is exact even above JavaScript's safe integer range and refuses exhaustion.

Finally independently read the child's `/data/state.json` `native.summary_cursor`
and `recent_journal` as audit-summary.md requires. A sent outcome is not journal
acceptance. Synthetic native tests use real Wasm guests, host-derived senders,
committed-file reopen and WAL replay. They qualify neither live admission nor
live audit success. No live host, credential or deployment is touched here.

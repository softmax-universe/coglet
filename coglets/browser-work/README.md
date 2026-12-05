# browser-work/v1

Deterministic sandboxed consumer for the frozen
[Face browser do contract](../../docs/face-browser-do-contract.md).
It emits only ordinary `browser.open`, `browser.keep` and `intent.complete`
actions. Open always creates a new task-owned tab with label `Face browser`;
keep uses reason `result`. It never calls a model, interprets page material,
uses guest JavaScript, extracts content or logs request/result text.

This source is not installed or enabled by default. Missing trusted
`/code/browser-work/config.json` stages nothing. The Face speech-only manifest
and historical intent catalog are unchanged. Key-shaped test strings are not
enrolled identities.

## Configuration and custody

The closed configuration carries `binding`, `router_source`, `owner`, and
`origins` (1–64 exact HTTPS origin strings, without trailing slash). `binding`
is the complete `BrowserBinding` from `coglet-types::browser_work`: reserved
role, exact deployment key-backed consumer, reviewed Wasm digest, exact browser
adapter principal, both immutable catalog pins and positive generation.
Configuration is trusted provisioning, NOT registration, a grant, an origin
policy decision or private-disclosure authority.

The guest validates assignments and reserves its original browser action IDs
in the same transactional step as emission. It consumes authenticated browser
outcomes from the runtime-owned `/data/inbox.jsonl`, not arbitrary direct wake
events. Runtime admission denials use `runtime.action_rejected` with the original
ID and correlation. Only successful open and keep outcomes produce the fixed
summary `Opened the requested page.`. Errors use fixed messages, preserve error
codes and unknown-effect details, and never claim partial success. Deadlines,
Stop and configuration replacement/removal fence pending continuation. The
no-eviction request ledger is bounded at 128; exhaustion fails closed.

The guest retains the tuple, request digest, current operation ID and immutable
binding metadata, not URL/title/DOM/snapshot material. The runtime's private
receipt custody owns original arguments, successful open snapshot and browser
provenance. Neither an empty admission nor a guest-authored completion proves
an external effect.

## Required host integration before use

The host must authenticate key-backed registration and the exact loaded Wasm,
not a role hash or this config string; independently pin the same binding at
origin and executor; require the consumer's exact `intent.assign`,
`intent.complete`, `browser.open`, `browser.keep` and `browser.stopped` grants;
and recheck current authority, request cancellation, Stop, original deadline,
binding generation and exact-origin policy immediately before each effect and
final publication. Snapshot custody needs existing private execution authority;
non-private transport is not such authority.

WorkRouter must import authenticated retained runtime operation evidence and
validate the joined original IDs/correlation, argument digests, open tab/nav and
origin decision, executor/artifact/runtime/grant generations before accepting
successful completion. No new evidence field on `intent.complete` is allowed.
The Store terminal receipt must commit before a report can be published. Lost
or uncertain entry is nonretryable unknown; late outcomes remain audit-only.

These runtime/Store guards are not supplied by the guest config. The opt-in
`DeviceHandler::authenticate_browser_registration` API authenticates the current
exact signing-key delegation and installed code history/artifact. Store
`work_browser_pin_registration` retains immutable per-link binding generations;
replacement/removal fences pending tuples, and only explicitly pinned new links
select the new intent catalog. This metadata is not execution authority.

The private execution/receipt bridge is still absent: assignment, operation
proof projection and successful completion deliberately refuse. The existing
runtime dispatch record cannot be relabeled with a later installation observation.
Until admission-time provenance, current effect fences and the Store receipt join
are implemented and qualified, do not install/grant this as a working Face
consumer. Unconfigured and historical WorkRouter links retain the old intent pin
and refuse `do`. The later portable joined-custody leaf owns the full compiled
guest fault/recovery and receiver-ack matrix; native enrollment, publisher trust,
installation and provider proof remain separate qualification obligations.

## Focused development checks

    cargo test --locked --manifest-path coglets/browser-work/Cargo.toml --tests
    cargo test --locked -p coglet-types --test browser_work
    cargo test --locked --manifest-path coglets/face/Cargo.toml --tests

These exercise a mock transactional Host and syntax/shape rules, not native
browser effects or a joined authenticated execution path.

    python3 coglets/browser-work/check.py

This additional check builds bounded-memory Wasm, applies the existing R3
publication transform to a separate artifact and executes that actual guest in
WAMR against a schema-valid large synthetic snapshot and a later inbox receipt.
It proves the SDK's bounded WASI seek/read path and guest open/keep/result
staging, not authenticated receipt delivery, Store joining, enrollment or effects.
A plain unbounded `cargo build` output is not an admissible consumer artifact.

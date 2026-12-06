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
Before executor admission, `work_browser_request_pin` observes the already-admitted
origin's exact request digest/tuple and original binding/artifact under its writer;
`work_browser_pin_origin_request` imports that opaque local pin only if the executor
link and actual registration agree byte-for-byte. The immutable per-request join
is required again before assignment/effects/publication. A delayed generation-1
request cannot silently acquire the executor's newer generation-2 binding. These
non-deserializable pins are local custody metadata, not a new remote transport or
a source of grants; absent agreement refuses before executor admission.

The explicit local runtime path now retains authenticated assignment provenance
and original open/keep reservations in the existing WAL. It checks the installed
artifact, exact configuration, independent sessions/epochs and finite arguments
before reserving an opaque original transport attempt. It never returns public
operation bytes: one nonblocking poll under current Store/runtime/session custody
advances the attempt's monotone cursor across the whole ordinary socket frame
(four-byte length prefix and CBOR body, not a raw payload followed by an unchecked
buffered send). Pending releases the writer and the
next poll rechecks authority; lost/reopened attempts cannot recreate a sender.
Retained IDs are audit/reconciliation only, not permission to send again.
`browser.stopped`, source revocation
and explicit work fencing prevent continuation; historical receipts remain local
audit facts. Opaque joined projections contain IDs/digests/tab/nav/policy metadata,
not page material or URLs, and cannot be deserialized from guest or wire JSON.

The opt-in protected boundary requires `private-ownership-foundation` and refuses
unqualified receiver reads, status/tail/log and trace exports for the whole target.
Its reviewed program/configuration pin is sticky: replacing/removing the program
cannot turn private historical inbox bytes into a model input or public export.
This is containment/refusal, not a new private-export grant or qualified native
transport. Existing targets are unchanged.

Store exposes explicit local guarded assignment, pre-dispatch, joined receipt
import, completion and report-release methods. They compose current Witness,
original work/binding and actual runtime readiness under the Store writer; the
ordinary unintegrated adapter path cannot substitute a readiness boolean. A
terminal summary without the retained open/keep join remains unavailable.
Installation-only readiness cannot substitute for request-specific live authority
at completion/publication. `work_browser_fence_local` durably fences runtime
publication before Store cancellation and ordinary cancel delivery. Browser
registration refuses nonzero pinned WorkLink clock offsets: translating only the
outer deadline while rewriting the original tuple is not supported or inferred.
The managed TargetPin loader supports an explicit bounded flat catalog composition
for independently authenticated intent/browser pins; omission is unchanged.

Host integration is explicit and local-only: the installed separate-process
work-service adapter does not own these opaque runtime/session handles and stays
on v1; no remote evidence-transfer authority is inferred. The normal-library
composition test below exercises the guarded local path, not that installed
service. No protected browser target is enabled by default. Do not install/grant
this as a working Face consumer from component tests alone. Unconfigured and
historical WorkRouter links
retain the old intent pin and refuse `do`. The later portable joined-custody leaf
owns the full compiled guest fault/recovery and receiver-ack matrix; native
enrollment, publisher trust, installation and provider proof remain separate
qualification obligations.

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
It proves the SDK's bounded WASI seek/read path and guest open/keep/result staging.
On Linux the same command additionally runs
`signed_compiled_browser_joins_opaque_store_custody`: real signed consumer install,
negotiated public SurfaceSessions, actual compiled guest actions, framed socket
polls, authenticated runtime receipt admission, opaque import into origin/executor
Stores, joined completion and fixed report return under the Store writer. Missing
receiver installation and missing joined evidence are negative controls, and an
independent SQLite writer must be excluded during final publication. A local
post-terminal fence prevents subsequent publication while preserving audit facts.
Browser responses and peering ingress identity are trusted-host fixture inputs;
this is not native browser enrollment, cross-process custody transfer, a provider
result or the full portable fault matrix. A plain unbounded `cargo build` output
is not an admissible consumer artifact.

The reviewed Wasm SHA-256 is mandatory deployment data, authenticated against the
actual installed code. This check prints the actual artifact digest; it does not
create a signing key or approve deployment. Path remapping removes absolute source
strings but is not a byte-reproducibility guarantee: Cargo path-package identities
can still change code layout across checkouts. A rebuild with different bytes
requires its own reviewed exact digest; never substitute a role or source hash.

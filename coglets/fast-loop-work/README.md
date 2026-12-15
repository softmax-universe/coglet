# Fast-loop Face ask consumer

The opt-in [asynchronous Body Actor protocol](actor-protocol.md) runs installed
programs continuously without inner-loop LLM calls, with per-body preemption
and exact physical cancellation drain.

## Standalone Wasm guests

Run `rustup target add wasm32-wasip1`, then
`bash coglets/fast-loop-work/build-guests.sh /absolute/output/directory` from the
repository root. The script builds and R3-qualifies four independent ABI guests:

| Artifact | Manifest | Protected configuration |
|---|---|---|
| `fast-loop-ask.wasm` | `manifest.json` | `/code/fast-loop/work.json` |
| `mission.wasm` | `mission-manifest.json` | `/code/slow-loop.json` |
| `many-bodies.wasm` | `many-bodies-manifest.json` | `/code/many-bodies.json` |
| `body-worker.wasm` | `body-worker-manifest.json` | `/code/body-worker.json` |

Each binary exports its own `abi_alloc` and `handle`; it is not a native library
wrapper. The dispatcher and worker never fall through to the other role or the
Body Actor. Their opposite-role configuration is a conflict. As before, missing
configuration is inert. These artifacts do not install host grants or dispatch
live effects. The default Cargo feature remains `guest-ask`; manual role builds
must select exactly one `guest-*` feature with `--no-default-features`.

`python3 scripts/ci/work_execution.py` builds all four and executes native WAMR
entrypoint checks in addition to the existing Work joins.

## Opt-in Slow Loop mission protocol (FSF-3)

Install `mission-manifest.json` with protected `/code/slow-loop.json` and independent host grants. The trusted local router calls `RuntimeService::dispatch_local_slow_route` with the paired Fast and Slow coordinators, its actor and Fast's current clock to drain committed routes in order. Slow consumes the authenticated Fast route through the runtime-owned inbox wake. Pin Fast in `fast` for routes and existing `slow.control` events. The existing `planner` pin remains the source of direct `slow.intent`.

Configure `gateway` with the exact hub identity and `skills` with installed versions, such as `{"place":1}`. Slow separates its standing policy and skill catalog from the routed request and active progress.


Each local planning turn has a 60-second logical deadline. Three consecutive
matched turn timeouts clear the local planner continuation and increment its
epoch. A successful reply, a non-timeout failure or an owner cancellation
breaks the streak. The next owner-directed turn builds from the active mission
and its verified progress. Rotation preserves outstanding body custody and
request fences, and late replies from retired turns are ignored. Fast rejects a
delayed acquisition from a plan routed before an owner stop or healer halt.

Suggested mechanism: route `slow.start/step/cancel/resume/release` to Fast Loop with authenticated sources. Replacement cancels unfinished tasks locally and waits for physical pause acknowledgement. Refusal yields `needs_help`; fresh reconciliation can retry, never replay uncertain effects. Only verified receipt counters `evidence.changed/cleared/placed/collected` advance progress; plan exhaustion below target yields `needs_help`. `intent.report` carries `mission`, `intent`, `status`, `progress`, `question`; FSF-4 projects this stream, not Factory/background work.
State is capped at 64 KiB, tasks at 64, lifetime requests/missions at 128; IDs never recycle. Authentication, grant revocation, durable delivery/reconciliation and lifecycle remain host responsibilities. Run `cargo test --locked --test fsf_mission_progress` for public wake and real Fast Loop reducer tests; no live world, LLM or deployment is claimed.

This optional ABI 1.0 guest implements the finite ADR-0051 `intent.assign` →
`intent.complete` boundary for Face work: **ask** via `coglet-fast-loop::FastLoop`
and its real `Context::llm` asynchronous `llm.complete` gateway path, plus
owner-scoped **remember** and **recall** via `coglet-memory::Index` over
`/data/memory-state.json` (and optional provisioned `/code/memory/seed.json`).
`ask` never reads or injects memory state or seed snapshots, and model text is
returned as data, never executed.

## Provisioning and authority

Install the reviewed intent catalog (SHA-256
`7deaacd8a9e63758a25a1a4c8ff47ec994ea104b826d734bd4419e9c12bbe346`),
register this executor with the durable WorkRouter, install the guest and its
manifest, and supply trusted `/code/fast-loop/work.json` with exactly:

```json
{
  "catalog_sha256": "7deaacd8a9e63758a25a1a4c8ff47ec994ea104b826d734bd4419e9c12bbe346",
  "router_source": "surface:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
  "owner": "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  "executor": "coglet:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
  "llm_sender": "hub:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd",
  "route": "reasoning"
}
```

These are example exact identities, **not grants**. Provision executor to match
its installed manifest identity. No wildcard source, owner, executor or gateway
is accepted. Owner and executor must differ. `router_source` is the authenticated
WorkRouter adapter, not the Face payload's claimed actor. The guest cannot
authenticate arbitrary source/owner strings supplied by a caller. The host must
stamp/authenticate event sources and independently check **current exact actor,
owner and scope grants at entry and result disclosure**, including model access
and provider export, and refuse stale/revoked authority. A config file or valid
catalog payload is not that check. No TrustedLocal/admin authority is borrowed.
There is no memory attachment or implicit private-data export here.

Legacy compatibility provisioning uses `/code/fast-loop/work-clock.json` (`CLOCK_PATH`):
`ClockMapping` metadata projects the immutable origin tuple deadline into the
executor's local clock without changing the 30-second ceiling. Missing, expired,
changed or malformed metadata refuses work and quarantines pending replies.
This file is not authentication: native admission, actual-runtime/peer custody
and writer-edge checks must supply and independently enforce the mapping before
production use. Do not manually align clocks or patch a file to authorize work.
This foundation alone is not ready for an installed-runtime rollout.

Request-bound mode reads the optional runtime-reserved
`/data/runtime/work-clock.json` (`PROJECTION_PATH`), a canonical closed
`{requests: {request_id: {body, correlation, mapping}}}` object bounded to
128 immutable rows and 1 MiB. Each full original body/correlation is checked
before deriving a local deadline; unrelated rows cannot lend or renew a mapping.
Once selected, this mode persists across guest-state reopen and never falls back
to the legacy code file, even after malformed/absent projections. Pending asks
retain their exact selected row until terminal/expiry; appending another request
does not change that meaning. Native admission and current writer checks are
still required: manually creating this replay data grants no authority.

The manifest declares required operations, not permission to perform them.
Production provisioning, daemon installation, gateway configuration, authorization
and WorkRouter receipt custody remain host responsibilities. This leaf alone is
not a deployed end-to-end Face work feature or a security qualification.

## Bounds and lifecycle

* Closed nine-field assignments, exact lowercase IDs, positive epoch, bounded
  4096-byte question, original correlation and deadline (at most 30 seconds away).
* One in-flight gateway request. Busy admissions get a finite failed completion
  (`resource_exhausted`), not a second model call. Refused gateway admission gets
  `unavailable`. Gateway failure/malformed or oversized answer is never success.
* Only the configured authenticated gateway and retained SDK request ID can
  complete work. HTTP answer shape is `{text,input_tokens,output_tokens}`;
  recorded/replay answers may use `{text}`. Text is 1–4096 UTF-8 bytes.
* The original seven-field identity tuple and correlation are retained for
  completion. Duplicate/conflicting request-ID reuse is ignored, including after
  terminal completion, expiration or config removal. A lifetime 128-entry ledger
  never evicts; exhaustion fails closed. Do not delete state to retry uncertain
  effects; lifecycle/reset and durable receipt reconciliation belong to the host.
* One logical-time timer per accepted request. Every wake fences expired work
  **before** consuming replies. Expired answers produce no completion/disclosure;
  the durable WorkRouter owns deadline termination and unknown receipts. This
  guest does not mint a later deadline to publish a late result. It cannot undo
  an already started provider call or assert cancellation of that call.
* Config removal drops pending mappings and SDK requests but retains replay
  fences. Replacement is refused once initialized; it never rebinds old work.
* Guest state/effects require the runtime's atomic transaction. State stores only
  binding metadata and bounded SDK counters/cursors; request-bound pending state
  also retains its exact bounded original request body (including ordinary text),
  cleared at terminal/expiry. It does not retain the answer;
  terminal SDK plans are cleared in the same transaction. Host inbox/LLM trace
  retention and privacy policy are separate from this guest state.

## Build and test

Run from this directory so the leaf Wasm memory limit is applied:

```sh
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
bash build-guests.sh

```

`tests/work.rs` exercises the real guest/SDK imports with a synthetic host,
including gateway-shaped success, identity denials, original tuple correlation,
foreign/duplicate replies, admission failure, deadlines, config fencing and
no-eviction bounds. It does **not** authenticate real network peers or claim a
live provider, independent authorization, native app integration or crash receipt
reconciliation proof.

## Goal-serving safety

The Slow mission configuration accepts `window_steps` (1–64, default 3),
`window_us` (positive logical microseconds, default 30 million), and optional
paired `memory`/`coworld` pins. With those pins, dispatch waits for an authenticated
`memory.snapshot` and checks its live set-aside registry. Tasks carry an installed
`version` (default 1); Fast Loop repeats the authoritative check before actuation.

Verified receipt counters, not dispatch/UI estimates, feed a goal-local bounded
watchdog. Net progress resets the flat window. N successful flat steps or an
emitted timer after M microseconds triggers one wider `goal.audit`, a full-budget
Optimizer `feature.request` with episode trace, a `slow.set_aside`, and mission
reconciliation (`needs_help`). Three distinct authenticated `slow.serving`
`does_not_serve` signals for that mission also audit. In-flight work is cancelled
through Fast Loop's existing physical fence; a watchdog never invents a pause ack.

## Opt-in one brain, many bodies

The same guest binary also exports the `many::wake` path through its normal
`wake`. Existing configurations and single-body private protocols are unchanged.
Install **one** of these roles per instance, with the matching example manifest:

- Dispatcher: `/code/many-bodies.json`, shaped as `many::Config`. `brain` pins
  one `fast` (this instance), `slow`, `face`, `factory`, and `memory` coglet.
  `workers` lists 1–16 independent `{coglet, body, skills}` bindings. Worker IDs
  and body adapter sources must be unique. Use `many-bodies-manifest.json`.
- Worker: `/code/body-worker.json`, shaped as `many::WorkerConfig`, with
  `{coglet, dispatcher, memory, body, skills}`. Install the same binary in each
  independent worker runtime, changing its identity/body binding and manifest
  ID. Use `body-worker-manifest.json`. Do not install the existing ask or slow
  mission configs in these worker instances.

Principal values are full `coglet:` / `surface:` IDs with 64 lowercase hex digits.
Installed configurations are immutable once checkpointed. Provisioning supplies
existing host grants and authenticated event delivery; none of these payloads
creates authority. The deployment must bind the dispatcher config's `fast` and
worker config's `coglet` to their actual running identities (the host also checks
all emitted identities). Keep the existing shared slow/face/factory/memory
instances; workers carry a memory principal reference, never a local memory
snapshot, index, LLM, or cloned brain.

The installed slow source sends `many.submit` with `{parcels: [...]}`. Each parcel
has `{id, skill, region: {space, min: [x,y,z], max: [x,y,z]}, resources: [...]}`.
Boxes are half-open, nonempty integer regions. Any intersecting region in the
same space or shared exclusive resource rejects the entire submission. These
reservations include queued and cancelling work. Unsupported skills are refused.
Admission is bounded to 128 lifetime parcel IDs; IDs are never evicted or reused.

The dispatcher emits `worker.assign` with an `Assignment` (worker, installed body, monotonic
lease, shared memory principal, full parcel), filling idle capable workers in
installed order. Route it to that exact worker as an authenticated event from
`brain.fast`. The worker emits `body.work` with `{body, assignment}`. The body
adapter must enforce the declared parcel boundary and installed skill, and sends
`body.receipt` from its authenticated installed source with
`{action: <body.work action ID>, receipt: {assignment, outcome: "completed" | "failed"}}`.
Both outcomes certify the operation has terminated and its resources are drained.
Workers forward validated `worker.receipt` events; route these to the dispatcher,
which emits `many.report` with `{memory, completed, receipt}`. Only completed
parcels count; no dispatch or cancellation increments progress.

For independent cancellation the installed slow source sends `many.cancel` with
the exact assignment. Route the emitted `worker.cancel` to that worker. Its
`body.cancel` uses `{body, assignment}`. The body must fence/drain that lease
before returning `body.receipt` with the **cancel action ID** and outcome `drained`.
Completion of the old work action cannot acknowledge cancellation. Worker and
spatial/resource reservations remain held across restart, missing receipts, or
transport loss until the matching authenticated drain arrives. Duplicate and
stale receipts cannot free a replacement lease. State and staged effects require
the runtime's ordinary atomic step commit; adapters must preserve delivery IDs.
There is deliberately no timeout-based release, retry, lease stealing, or new
security subsystem. This primitive requires parcel-aware body adapters and
parcel-aware adapter integration; it does not retrofit existing adapters.

Production composition is available as `coglet_runtime::many_bodies::Composition`.
Open it with one private WAL path, the shared `Config`, and ordinary runtime
setup documents for fast and each worker. It checks the installed role files
against that config and pins each body to its canonical WAL for the process
lifetime. Dropping an owner allows that same WAL to recover; a different WAL
cannot take over, including while an operation is unresolved.
The WAL lock prevents a second owner of the same composition across processes;
separate processes still require the adapter supervisor's existing custody.
`submit`/`cancel` are trusted-local slow-loop ingress. While `next_target` is set,
select that installed runtime's engine and call `step`; committed actions route
worker assignments, cancellations and receipts without manual forwarding.
Slow, face and factory remain existing external services, not cloned worker
engines. All five brain identities read the same WAL-backed report collection
through `memory`, including full parcel assignments and terminal outcomes.

Bind each adapter's existing `OutputGate` with `bind_output`. The composition
never enables it. `commands` exposes committed work/cancel commands; `publish`
calls one nonblocking adapter send under that gate, after durably marking the
attempt. Supply a trusted runtime logical clock callback: deadlines are checked
under publication custody. The send callback retains the adapter's existing
grant/catalog/epoch checks. Cancel publication follows the original work attempt;
terminal or replaced flights cannot publish. Supply terminal responses through `receipt` from the authenticated
adapter connection. This trusted-local API does not authenticate string IDs;
do not expose its methods directly to untrusted network callers. A failed or
interrupted publication is unknown and is never automatically retried. Reopen
with the exact original config/setups; pending routing, flights, commands and
shared reports survive, while gates must be explicitly rebound. Each runtime's
journal is retained in the composition WAL and available through `journals`.
This opt-in library composition does not start a daemon or provision grants.

Permanent runtime acceptance tests are in `crates/coglet-runtime/tests/integration/many_bodies.rs`:
`cargo test --test integration --locked -p coglet-runtime --no-default-features `. -- many_bodies::
They execute the guest Context against the real transactional StepHost and WAL,
including connected concurrent outstanding work, shared memory results, cancellation/drain,
nonoverlap, authenticated-source refusal, restart and deterministic replay.
They do not qualify physical adapters or Wasm engine execution.

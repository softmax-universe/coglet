# Fast-loop Face ask consumer

## Opt-in Slow Loop mission protocol (FSF-3)

Required invariant: one active mission, atomic replacement of unfinished tasks,
receipt-only progress, and Fast Loop-only body custody. Install protected
`/code/slow-loop.json` with exact `coglet`, `fast` and `planner` identities and
independent host grants; install `mission-manifest.json` instead of the default
ask manifest (same guest, opt-in routing, no LLM/body grants). The exported wake consumes authenticated `slow.intent`
events from that planner and `slow.control` from Fast Loop. The planner translates
Fast Loop's `slow.route` into a closed `UserIntent` (see `src/mission.rs`): explicit
`extend | preempt_pause | replace | query`, unique request/mission IDs, target,
unit, phase, one evidence counter and bounded installed-skill tasks. Natural
language classification and product-specific planning are embedding concerns;
this is not a new WorkRouter catalog or a deployed product route.

Suggested mechanism: route emitted `slow.start/step/cancel/resume/release` back
to Fast Loop and return its controls without changing authenticated sources.
Replacement marks unfinished old tasks cancelled immediately, but dispatch of
the replacement waits for Fast Loop's physical pause acknowledgement. A pause
retains the mission for reconciliation, never blindly replays an uncertain step.
Only verified Fast Loop controls carrying `evidence.changed/cleared/placed/collected`
advance progress; exhausting a plan short of its target yields `needs_help`.
`intent.report` carries `mission`, `intent`, `status`, `progress` and `question`.
FSF-4 consumers must project that stream, not Factory/background work.

State is capped at 64 KiB, tasks at 64 and lifetime request/mission IDs at 128;
IDs are never recycled. Source authentication, grant revocation, durable effect
delivery/reconciliation and installation lifecycle remain host responsibilities.
Run `cargo test --locked --test fsf_mission_progress` for the public wake and
real Fast Loop reducer tests. No live world, LLM or deployment is claimed.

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
cargo build --locked --release --target wasm32-wasip1
```

`tests/work.rs` exercises the real guest/SDK imports with a synthetic host,
including gateway-shaped success, identity denials, original tuple correlation,
foreign/duplicate replies, admission failure, deadlines, config fencing and
no-eviction bounds. It does **not** authenticate real network peers or claim a
live provider, independent authorization, native app integration or crash receipt
reconciliation proof.

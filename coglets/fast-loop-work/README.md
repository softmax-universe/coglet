# Fast-loop Face ask consumer

## Opt-in Slow Loop mission protocol (FSF-3)

Required invariant: one active mission, atomic unfinished-task replacement, receipt-only progress, Fast Loop-only body custody. Install `mission-manifest.json` instead of the default ask manifest (same guest, no LLM/body operations), protected `/code/slow-loop.json` with exact `coglet`, `fast`, `planner` identities, and independent host grants.
The exported wake accepts authenticated planner `slow.intent` and Fast Loop `slow.control`; the embedding translates `slow.route` into closed `UserIntent` (`src/mission.rs`): explicit `extend | preempt_pause | replace | query`, unique request/mission IDs, target/unit/phase/evidence counter and bounded installed-skill tasks. Natural language classification and product planning stay in the embedding, not a new WorkRouter catalog.

The [Fast concierge](../fast-loop/README.md#fast-concierge) provides the mode,
intent and context hint in the `slow.route` handoff. The authenticated embedding
maps these into the existing reconciliation choices and carries
`concierge_acked` and `concierge_reply` into `slow.intent`. A confirmed
non-question acknowledgement marks the initial working report so Face keeps
the progress projection without repeating the preamble. Later receipts,
terminal reports and requests for help retain their normal delivery. Displayed
goal titles omit the private `[concierge]` and `[concierge_acked]` markers.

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
cargo build --locked --release --target wasm32-wasip1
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

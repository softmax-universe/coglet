# Reference guarded fast loop

## FSF-1 live routing and body custody

The exported `wake` routes live inputs through `live_driver()` first. Installed
bindings are local reviewed `Skill` values, not executable input from a request,
LLM reply, or remote memory. The counter policy remains a separate demonstration
capability, not the leased live body. Products replace the reference source pins
and `body.*` bindings with their own adapter/skills; this slice does not install
an OS/game adapter, implement Slow Loop planning, or send Factory tickets.

Required invariants:
- All user requests, world observations and surprises enter this router before
  Slow Loop. Known skills/reflexes stage deterministic actions without an LLM;
  novel/multi-step inputs emit `slow.route` with the original envelope/correlation.
  The manifest bounds guest handles to 50 ms; it does not bound physical completion.
- Fast Loop is the sole body writer. Slow Loop submits installed skill IDs through
  `slow.step`, never raw capabilities. One effect is outstanding at a time.
- A staged pause is not a physical fence. The adapter must stop/drain older work
  and reject older lease tokens before confirming the pause. Missing/failed pause
  confirmation retains custody and reports `preempted`/`body_unconfirmed`; a later
  same/higher-priority reflex retries a terminally failed pause with a fresh fence, never
  authorizes overlapping effects. This is not manage-port runtime pausing.
- Only matching authenticated terminal receipts advance `verified_step`. An
  unknown interrupted step or a world-changing reflex returns `preempted` for
  reconciliation. A checkpoint-preserving reflex permits explicit `slow.resume`
  of the exact mission/verified step under a fresh lease; it never replays a step.
- Installed live skills declare an `ExpectedResult` delta, persisted with their
  pre-action local world snapshot and sent as `expected_delta`. Only matching
  authoritative receipt `result.state` evidence can verify that delta; an empty
  success is not progress. `world.observation {state}` refreshes the bounded local
  snapshot without a remote-memory hop. Surprise/failure bans the canonical
  `(operation, arguments, pre-action state)` identity across reopen; the bounded
  ban set fails closed at capacity rather than forgetting. Changed world evidence
  permits tactical replanning, not blind same-state repetition.
- Tactical `out_of_reach`, `occupied`, missing materials and unknown failures stay
  in Slow Loop, regardless of retry count. Missing operations/reusable skills and
  three distinct same-key policy surprises emit deduplicated `feature.request`
  toward Optimizer. Adapter/planner producers classify genuine gaps explicitly;
  the router never infers missing code from a generic `not_found`/world obstacle.

Suggested private application protocol (not a new frozen ABI):
- Source pins: `USER`, `WORLD`, `SLOW`, `BODY` in `src/lib.rs`.
- `user.request {intent}`; `world.observation {reflex?, ...}`;
  `world.surprise {reflex?, reason, key}`. An installed hazard reflex takes
  precedence over escalation. The source-global sequence deduplicates delivery.
- `slow.start {mission}` acquires a lease and a zero verified cursor;
  `slow.step {mission, lease, step, skill}` admits only the next verified step.
  `slow.release {mission, lease}` releases completed/cancelled work only when no
  body action is outstanding. `slow.resume` also requires `verified_step`.
- `slow.control` reports acquired/pause/verified/resume_available/resume/preempted/
  released. `body.pause {lease, action_id}` requires an authoritative matching
  outcome with `result: {paused:true, lease}`, or a pinned adapter's
  `body.paused {lease,pause_id}` after fencing. Queued replacements preserve their
  own correlation, not the acknowledgement's correlation.
- Terminals arrive only through ABI `runtime.inbox` plus `/data/inbox.jsonl`.
  The router validates the entire wake-announced canonical range, embedded
  schemas, sender/index/wake bindings, correlation and action IDs before effects.
  Runtime-authored rejections and synthesized outcomes use the target coglet pin.
- `/data/live-routing.json` persists the lease, cursor, flight, pause, inbox cursor
  and bounded escalation latches. Runtime transactional rollback owns crash safety;
  a missing receipt never becomes success or permission to retry a physical act.

Offline acceptance: `cargo test --locked -p coglet-fast-loop-reference` runs
`tests/routing.rs` and `compiled_live_routing_pause_receipts_resume_and_escalation`
on real WAMR and Wasmtime (twice each, comparing all state/effect bytes). Live
request handle microseconds are printed by the compiled replay with `--nocapture`;
module admission/instantiation and physical adapter completion are not included.


A runnable ABI 1.0 Rust → `wasm32-wasip1` counter coglet using the additive
`coglet_fast_loop::policy` SDK. The existing `FastLoop`, `Controller`, `Config`,
`State` (including its serialized bytes) and `Stats` are unchanged. This is a
reference policy, not a product policy or an autonomous policy installer.

## Build and run

From the workspace root (Rust's `wasm32-wasip1` target is required):

```sh
cargo rustc --locked -p coglet-fast-loop-reference --lib --release \
  --target wasm32-wasip1 -j 8 -- -C link-arg=--max-memory=16777216
cargo test --locked -p coglet-fast-loop-reference -j 8
```

The tests compile the guest from current source into a separate target subdirectory,
apply the existing R3 publication transform, and execute it through real WAMR and
Wasmtime engines with a restricted in-memory WASI overlay. They require both engine
build prerequisites (including CMake/a C compiler for WAMR). Ordinary workspace CI
reaches these tests: this coglet is a workspace member. No external service or LLM
is contacted. Each step uses a fresh guest instance. R3 fixture resource pins allow
8 MiB / 5 million operators for the Rust SDK/validator guest; production publication
admission still applies its own pins, unchanged by this fixture.

`manifest.json` supplies the reference identity, subscription, required grants and
budgets. Before running outside the harness, use the existing R3 publication path
for the compiled module. The untransformed Rust artifact is not an admission proof.

## Inputs and custody

- Observation: `counter.state` event, payload `{"count": 0}`.
- Proposed action: `counter.add`, args `{"delta": 1, "from": 0}`. The adapter
  should apply the delta only at the named starting count. The next observation
  must contain the predicted count. Invalid counts/overflow abstain and escalate.
- `/data/policy-state.json`: private-field `PolicyState<CounterPolicy>` with
  `current` and one `previous` version. Missing state means **no policy** and
  therefore abstention, never an implicit permissive policy.
- `/data/surface-state.json`: observations, outstanding prediction, surprise
  history, action bans, counters, inbox cursor, pending slow request, set-aside
  IDs and optional integer recurrent carry. This is a separate resettable episode
  checkpoint, but do not reset it mid-episode: that would discard bans/predictions.
- `/data/inbox.jsonl`: runtime-owned canonical JSONL. Only wake-announced lines
  are read; the entire unread range is ABI/schema/canonical-byte validated before
  application. Malformed ranges fail the step closed (the transactional runtime
  rolls back all files/effects).

To bootstrap/install, deliver an inbox event of kind `policy.install` from the
configured policy authority (`AUTHORITY` in `src/lib.rs`), with this payload:

```json
{"version":1,"policy":{"delta":1},"slow_required":[],"set_aside":[]}
```

The runtime authenticates/stamps `sender == event.source`; the driver additionally
binds that sender to `GuardedConfig.policy_authority`. Direct routed install events,
foreign senders, repeated/older versions and arbitrary `llm.reply.output` cannot
install policy. `AcceptedPolicy<P>` has no public constructor or deserializer;
`PolicyState::install` takes only that accepted token. Checkpoint files themselves
are trusted manager/runtime state, **not** an authentication channel for untrusted
input. This mechanism is not a signature or the future promotion-gate attestation.

## Guard contract and follow-up APIs

`GuardedController::fast_step` receives read-only policy/surface views and a
`Budget`; its only action result is `PredictedAction { kind, rule, args, expected }`.
`ExpectedResult` supports JSON-pointer equals/changed/present and SHA-256 over
compact sorted-key integer-profile JSON. Floats in observations, policies,
predictions or restored checkpoints fail closed.

Failed predictions record `Surprise`, ban the action identity (capability + args,
not its rule label or expectation), skip action emission on that observation and
stage `llm.complete`. Other actions may run on later ticks, but banned actions never
run again, including after installation/rollback. Bans are capped at 128; reaching
the cap abstains on every action rather than evicting a ban. Slow requests are
single-flight, advisory, and time out in observation ticks (not wall time).
`slow_required`, installed `set_aside`, and `SurfaceState.set_aside_ids` are checked
before **every** emission. Missing policy, budget exhaustion and controller
abstention also escalate. Only a newer authenticated policy install resolves the
escalation latch; successful LLM advice alone does not authorize new policy.

`PolicyState::rollback()` consumes the previous version without a network request;
it cannot oscillate back into the failed version. The driver also rolls back after
`OFFLINE_ROLLBACK_SURPRISE_LIMIT` (3) consecutive failed predictions if requests
were refused, failed or timed out. Verified predictions reset the failure streak;
abstention does not. Rollback keeps bans and clears recurrent carry.

**Wave B Slice 4:** build authenticated `SetAsideStatements` handling on
`GuardedLoop::wake`'s validated inbox path, updating `SurfaceState.set_aside_ids`;
`RuleId`, `PredictedAction.rule` and the unconditional pre-emission check already
provide the enforcement seam. There is deliberately no new frozen envelope/schema
in this slice, and no unauthenticated runtime setter. Rich policy selection,
metacognitive messaging, authority provisioning, inbox compaction, gate attestations
and neural carry update semantics remain follow-up work.

## Named acceptance tests

SDK (`cargo test --locked -p coglet-fast-loop -j 8`):

- `verified_expected_result_executes_without_llm`
- `surprise_never_repeats_and_escalates`
- `slow_required_and_set_aside_abstain_and_escalate`
- `rollback_restores_previous_offline`
- `surprise_limit_rolls_back_when_requests_refused_or_timed_out`
- `deterministic_state_and_effect_replay`
- Authentication/advisory-only reply, dynamic set-aside, malformed inbox, float
  checkpoint and predicate tests; compile-fail doctest for missing prediction.

Compiled guest (`cargo test --locked -p coglet-fast-loop-reference -j 8`):

- `compiled_guest_verified_expected_result_zero_llm_cross_engine_replay`
- `compiled_guest_surprise_never_repeat_escalation_cross_engine_replay`
- `compiled_guest_slow_required_set_aside_cross_engine_replay`
- `compiled_guest_offline_rollback_cross_engine_replay` (refusals and timeouts)
- `reference_manifest_passes_frozen_schema`

Every compiled-guest scenario is replayed twice on each engine; all state-file
bytes, SHA-256 file-map hashes and effect bytes must match across re-execution and
engines. This verifies actual guest execution at the shared `Engine` seam, not WAL
crash recovery or live network authority provisioning.

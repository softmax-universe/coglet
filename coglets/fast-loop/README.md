# Reference guarded fast loop

## FSF-1 live routing and body custody

The exported `wake` checks user, world and surprise inputs against installed skills. Installed reflexes use the deterministic body path. The [Fast concierge](#fast-concierge) handles novel user requests and steering. Tactical obstacles remain in Slow Loop. Only missing operations/reusable skills or three same-key policy surprises emit deduplicated `feature.request` toward Optimizer.

Fast Loop is the sole body writer. Mission/lease/next-step checks fence Slow Loop work; only matching authoritative receipt-state evidence verifies installed `ExpectedResult` deltas. Surprise/failure durably bans operation/args/pre-state repetition; changed authoritative observations permit tactical replanning. Capacity fails closed.

Suggested private protocol: `user.request {intent}`, `world.observation {reflex?,state?}`, `world.surprise {reflex?,reason,key}`, `slow.start {mission}`, `slow.step {mission,lease,step,skill}`, `slow.release {mission,lease}`, `slow.resume {mission,lease,verified_step}`. `slow.control` reports custody. `body.pause {lease,action_id}` needs pinned physical drain/fence acknowledgement via `result:{paused:true,lease}` or `body.paused {lease,pause_id}`. Failed fencing drops the preempted cursor but retains body custody until a fresh fence; stale receipts cannot resume it.

Terminals use schema-validated ABI `runtime.inbox`; bounded reads and independent durable offsets avoid lifetime-history limits. Runtime owns atomic rollback. Source pins/`body.*` are reference adapter hooks, not a deployed physical body or planner; no frozen ABI changes. `/data/live-routing.json` is private.

Acceptance: `cargo test --locked -p coglet-fast-loop-reference` exercises public-entry routing and real WAMR/Wasmtime traces twice each, comparing all state/effect bytes. `--nocapture` prints request-handle timing: the 50ms guest budget excludes admission and physical completion.

## Fast concierge

This private application protocol runs in the reference Fast guest. Both
`user.request` and `user.steer` use the installed user source pin and sequence
fence. They carry `intent` plus optional compact `mood`, `owner_state`,
`user_state` and `factory_summary` text. The embedding should mark semantic
status queries with `kind: "status"`. Fast handles those and common status
phrases locally using its goal and verified body cursor. Installed skills bypass
the model and continue to use the same body lease and receipt checks.

For novel requests, provision the gateway route `concierge` and grant the Fast
guest `llm.complete`. The system message contains standing policy and the
installed skill-trigger catalog in installed order. It is byte-identical for
that installation across requests and both rounds. The separate user message
contains the current request, goal, phase, the optional text fields above and
up to five completed user/Face exchanges as text pairs. The two UTF-8 strings
together may use at most 10,000 bytes. Fast clips individual fields, flattens
control characters and checks the serialized prompt before staging it.

Gateway replies come through the existing `llm.reply` inbox path. A reply has
to match the installed gateway source, current request ID and original user
correlation ID. Fast keeps one pending decision. New work and reflexes supersede
older decisions. Status queries leave pending work alone. The concierge checkpoint
is stored separately at `/data/concierge.json` so it cannot consume body
checkpoint capacity. The model text must
encode one JSON object with the following choices.

- `face_reply: {kind, text}` stages the existing application action
  `face.say {text}`. The embedding forwards it under the pinned router identity
  to the Face inbox with the same correlation ID. Face owns playback and
  applies its speech fences. The reply kind is `answer`, `status`, `clarify`
  or `ack`.
- Only an `ack` without a question can accompany
  `route_slow: {mode, intent, context_hint}`. The mode is `start`, `steer` or
  `cancel`. Fast stages Face first and adds `concierge_acked: true` and
  `concierge_reply` to the existing `slow.route` handoff. The flag records a
  staged acknowledgement. See the [Slow mission handoff](../fast-loop-work/README.md).
- A first-round object containing only `load_context: true` allows one
  bounded, read-only read of the local `/data/factory-summary.txt` projection.
  It replaces the factory-summary field for the final model round. The model
  cannot select a path or a remote read. A refusal, failure or unusable decision
  yields a Face-only reply. A clarification always suppresses routing.

The HTTP gateway accepts legacy `{prompt}` or separate `{system,user}` under
the configured total byte ceiling. It forwards the split as OpenAI system/user
messages or as Anthropic top-level system text and a user message. This lets a
provider reuse its stable prefix where eligible. Optional OpenAI
`cached_tokens` is validated output telemetry. The gateway bills all measured
input tokens at the configured rate.

Offline qualification uses the `routing` and `concierge` test targets, the
Slow `fsf_mission_progress` target, the Face `fsf_surface_projection` target,
and the LLM `providers` and `http_pool_codec` targets.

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

## FSF-5 local safety projection

Required invariant: world-mutating installed skills declare receipt postconditions
and a world-memory ExpectedDelta; a surprise never authorizes an identical
`(op,args,state_hash)` retry. The local state hash excludes lease, revision and
prediction labels. Configured dispatch refuses missing memory, missing bindings,
stale skill versions and live set-aside entries. No remote query is performed.

Suggested mechanism: provision `/code/live-safety.json` with `memory` (distinct
authenticated source), `coworld`, and `skills` keyed by installed trigger. Each
binding contains `version` and `delta: {world: ExpectedResult, evidence: {placed: 1}}`.
The legacy reference body bindings remain receipt-only when this configuration
is absent; they are not a deployment of world-memory verification. Removing or
changing a pinned safety configuration fails closed.

An admitted local memory host forwards `Memory::safety_snapshot()` as
`memory.snapshot`. Commit `VerifiedWorld` from an authenticated action receipt,
then deliver its snapshot before the terminal outcome; verification requires a
newer revision, the exact receipt ID, the declared world predicate and receipt
evidence. Missing/stale evidence is a surprise, not permission to advance.
Three structural surprises locally deny the skill and emit a CAS `memory.write`
plus `feature.request`. A lost/conflicting write cannot clear that local deny.
A `slow.set_aside` from the pinned Slow Loop uses the same path.

Registry rollback metadata emits `optimizer.rollback`; only the authorized
Optimizer host consumes it using `routing::safety::rollback` and its ManagePort.
The port must select retained, admitted known-good artifacts and use the existing
`manage.patch` admission/grant boundary, never rebuild or install memory data.
A changed installed version refuses rollback; repeated delivery after successful
rollback does not patch twice. Failed rollback leaves dispatch sidelined.

Offline acceptance: `cargo test --locked -p coglet-fast-loop-reference --test fsf_safety_controls`.
This exercises public wakes, coworld persistence and the manage-port driver; it
is not a claim of a product adapter or real-world deployment.

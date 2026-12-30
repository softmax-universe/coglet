# Reference guarded fast loop

## FSF-1 live routing and body custody

The exported `wake` checks user, world and surprise inputs against installed skills. Installed reflexes use the deterministic body path. The [Fast concierge](#fast-concierge) handles novel user requests and steering. Tactical obstacles remain in Slow Loop. Only missing operations/reusable skills or three same-key policy surprises emit deduplicated `feature.request` toward Optimizer.

Fast Loop is the sole body writer. Mission/lease/next-step checks fence Slow Loop work; only matching authoritative receipt-state evidence verifies installed `ExpectedResult` deltas. Surprise/failure durably bans operation/args/pre-state repetition; changed authoritative observations permit tactical replanning. Capacity fails closed.

Suggested private protocol: `user.request {intent}`, `world.observation {reflex?,state?,owner?}`, `world.surprise {reflex?,reason,key}`, `slow.start {mission,stop_epoch?}`, `slow.step {mission,lease,step,skill,progress?}`, `slow.release {mission,lease}`, `slow.resume {mission,lease,verified_step}`. `slow.control` reports custody. `body.pause {lease,action_id}` needs pinned physical drain/fence acknowledgement via `result:{paused:true,lease}` or `body.paused {lease,pause_id}`. Failed fencing drops the preempted cursor but retains body custody until a fresh fence; stale receipts cannot resume it.

Terminals use schema-validated ABI `runtime.inbox`; bounded reads and independent durable offsets avoid lifetime-history limits. Runtime owns atomic rollback. Source pins/`body.*` are reference adapter hooks, not a deployed physical body or planner; no frozen ABI changes. `/data/live-routing.json` is private.

Acceptance: `cargo test --locked -p coglet-fast-loop-reference` exercises public-entry routing and real WAMR/Wasmtime traces twice each, comparing all state/effect bytes. `--nocapture` prints request-handle timing: the 50ms guest budget excludes admission and physical completion.

## Scope-checked skill bundles (opt-in)

`routing::skill_scope` is pure-data selection over already-installed skills. If `/code/live-skill-scope.json` exists, each reflex/step lookup must pass its scope (adapter kinds any-of, domain tags any-of, required capabilities and preconditions all-of, negative exclusions refuse) plus revision/verification checks; otherwise the router stages `slow.route {reason:"skill_scope_refused", scope}` and no body action. A malformed or oversize catalog refuses closed. No file means unchanged behavior. Opting in requires existing `/code/live-safety.json` revision bindings and an available safety snapshot: absent revision evidence refuses. Context and verified-revision atoms are installer-declared metadata, not a verifier or live capability discovery. `Router::bundle` returns a composite's ordered member set (DAG; diamonds dedupe; cycles, unknown/stale/unverified members, and node/edge/depth/work/output bounds refuse atomically) and `Snapshot::replay` re-derives any outcome from digests of its inputs. Records are metadata, never code or authorization; adapter grants still gate effects. Acceptance: `cargo test --locked -p coglet-fast-loop-reference --test skill_scope`.

## Attention prompt for the router (opt-in)

`"router": true` in `/code/attention.json` makes each new concierge model
request carry only `{system, user}` from [working attention](src/attention.rs):
the configured system prompt, then presence, notes and the recent window. The
built-in concierge policy, skill list, request fields, history and factory
summary are all left out, and `load_context` is refused. So the configured
`system` must state the reply contract, and ingress must record an utterance as
an `attention.command` event no later than the wake that carries its
`user.request`, or the model will not see it. A prompt over the concierge bounds
gets the fixed fallback reply. Status, reflexes and the default request are
unchanged.

### Heard summary for Face (opt-in)

`{"enabled": true}` in `/code/attention-face.json` makes a wake emit
`face.attention_summary` `{summary}` (at most 2,048 UTF-8 bytes of JSON) when
the summary changes. It holds the presence fragment and the notes sent as
`heard_note`, newest first. A `note` is private working memory and is never
included, nor are the system prompt or raw events. A `presence` input replaces
the configured presence.

The deployment must also grant `face.attention_summary` and route it to Face;
the reference manifest does not request it. A refused emit is retried on a
later wake. A checkpoint that used `heard_note`, `presence` or this projection
is not readable by an earlier guest.

## Fast concierge

Novel authenticated requests use the bounded `concierge` gateway route. Status and reflexes stay local. A first-round context request can read one local factory summary. Fast stages `face.say` and may stage a [Slow handoff](../fast-loop-work/README.md).

### Run-aligned compaction (opt-in)

The caller may provide `/data/concierge-compaction.json`, at most 8 KiB:

```json
{"version":1,"covered":[["user text","reply text"]],"summary":"…","cold_at_us":0}
```

Each stored exchange is one run. `covered` repeats the oldest stored exchanges
exactly, and `cold_at_us` is the logical time from which the warm prefix has
expired. A new request then sends only the later exchanges, plus `summary` as
`exchange_summary`. Stored history and the system prompt do not change.

The result is ignored, and the request is unchanged, if it is early, stale or
mismatched, covers every exchange, has an unknown field or another version, has
a blank summary or one over 512 bytes, or would not shorten the request. It is
not read when the [attention prompt](#attention-prompt-for-the-router-opt-in)
is supplied. Nothing in this repository writes the file or checks the summary's
meaning.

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

### Local activity and receipt observations

The pinned world source can include `owner` on `world.observation` with normalized
`motion_cm`, `threatened`, `modifying_world`, `using_station`, and
`needs_assistance`. Omit the sample when the owner is unobserved or tracking
restarts. Fast Loop caches the inferred activity briefly and supplies it as
advisory context on the existing concierge and slow-planning paths.

For mission progress, supply comparable pre-action world state and
`action.outcome.result.state` for the same body. Counts for `changed`, `cleared`,
and `placed` are nonnegative cumulative counters in that state. For
`collected`, provide an `inventory` map keyed by the exact mission unit. A
matched receipt's progress claim must fit the corresponding positive inventory
gain or measured world delta. Missing observations cannot prove progress.

Three alive-to-dead transitions in five minutes or four consecutive failures of
the same installed operation in ten minutes halt automatic body acts. Use
`state.alive` on observations to report life transitions. Recovery drains any
in-flight act through the existing pause fence. A new actionable owner request
can rearm the loop. Owner stop and cancellation retain their existing fences.

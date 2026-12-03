# Reference guarded fast loop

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

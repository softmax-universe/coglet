# Offline decision recording replay

Run from the repository root:

    cargo run --locked -p coglet-fast-loop --example decision_replay -- sdk/fast-loop/tests/fixtures/decision_replay.json

The command takes exactly one regular JSON file and writes one JSON report. It
uses the existing `DecisionModelCoglet::wake` with an in-memory recording Host
and a fresh transaction overlay for every wake. No provider, model, router,
backend, capture device or input injector is started. Every emitted action is a
proposal only, including `decide.step`, `act.*`, memory writes and reports. The
configured state path is an in-memory key, never an output filesystem path.
Recorded sources are replay inputs, not proof of live authentication or grants.
This tool neither changes the decision implementation nor qualifies live latency
or closes the broader [decision-model idea](../../docs/ideas/decision-model-coglet.md).

## Recording

The fixture is a complete example. All config fields and `seed` are explicit:

- `config`: `coglet`, `control_source`, `observation_source`, `backend_source`,
  `state_path`, positive `action_timeout_us`, `allowed_inputs` (device/name pairs),
  and `memory_every` (zero disables memory proposals).
- `batches`: ordered objects with `step`, `logical_time` (microseconds), `events`
  (ordinary guest SDK Event JSON), and optional `refuse_emit` capability name.
  Steps strictly increase; logical time never decreases. Order within each event
  batch is preserved. Model result request IDs must be the recorded deterministic
  IDs, not references synthesized by this command. The fixture uses seed 42.
- `refuse_emit`: makes that batch's Host return `PermissionDenied` at the first
  matching proposal. The attempted prefix, including the refused proposal, is
  reported; every action and state write from that wake is rolled back. Replay
  then continues with the pre-wake state. This is recorded fault injection, not
  a grant policy. Other wake errors reject the entire report.

Freshness and stop ordering come from the existing algorithm: observations of
both kinds share one revision sequence; newer observations in a batch fence old
results even when those results appear first. A trusted stop/kill anywhere in a
batch dominates goals, observations and results and proposes releases for held
inputs. A refused release leaves all held inputs intact for a later retry.

## Report and limits

Each step includes `outcome`, `proposed_actions`, `committed_actions`,
`held_inputs`, cumulative `dropped_observations`, and SHA-256 hex digests.
`dropped_observations` is the helper's `State::dropped_frames` counter, including
superseded and old structured observations, not a count of rejected model
results. `final_held_inputs` is the last committed held set.

`state_digest` hashes compact serde JSON serialization of the existing State
(including its default representation before a first-wake rollback).
`action_digest` hashes the compact JSON array of committed actions for that
step; `proposed_action_digest` hashes the attempted proposal array. Field and
set order is deterministic for this executable. These are local diagnostic
digests, not a new wire format or cross-version ABI guarantee. A rolled-back
step has an empty committed array and the same state digest as before the wake.

Input is read through a 1 MiB + one-byte limiter. Before typed decoding, JSON is
limited to 32 container levels, 32,768 value nodes, 4,096 bytes per text value and
256 bytes per object key. There are 1–128 batches, at most 64 events per batch
and 1,024 events overall, 32 allowed inputs (names at most 128 bytes), and config
identifiers/paths at most 256 bytes. Each wake stages at most 128 proposals,
256 KiB per encoded action or state file. Output is limited to 4 MiB. Exceeding
any bound fails closed; bounded recordings are not guaranteed to fit the output
limit. The whole report is buffered before stdout, so malformed final batches
or semantic wake errors publish no partial report. Errors use fixed messages
and never echo input payloads or file paths. Successful reports intentionally
contain recorded proposal payloads and should be treated as private recordings.

Acceptance tests invoke the actual example subprocess:

    cargo test --locked -p coglet-fast-loop --test decision_replay_cli --test decision_stream --test decision_state

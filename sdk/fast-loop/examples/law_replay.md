# Offline pinned-law replay

From the repository root:

    cargo run --locked -p coglet-fast-loop --example law_replay -- sdk/fast-loop/tests/fixtures/law_replay.json
    cargo test --locked -p coglet-fast-loop --test law_replay_cli

This example invokes the existing `WatchesLoop::wake` and `apply_step`, not a
second implementation of law semantics. The sole input is a caller-owned JSON
recording. No provider, network, adapter, real action, secret or external state
is used. Host state files exist only in an in-memory map. The proposed action
and model-request envelopes are records, not authorization or execution receipts.
This is SDK-level offline replay, not native/live qualification or completion of
the full watches-and-laws idea. It is distinct from scheduled Python watch-wake
proposals: it actually executes the Rust law engine against observations.

## Recording version 1

The root has exactly `version` (1), `trusted_rules`, and a nonempty `records` array.
`trusted_rules` has exactly `pinned_laws`, `pinned_watches`, and `writable_verbs`.
The caller must supply pinned rules from its trusted config; never promote a
model reply to this field. Writable verbs are an explicit subset of `watch`,
`unwatch`, `law`, and `unlaw`. No verb grant permits shadowing a pinned name.

Each record is exactly one of:

    {"kind":"observe","observation":{"me":{"stop":true,"done":false}}}
    {"kind":"mutate","step":{"verb":"Unlaw","name":"stop"}}

Rule, expression and step shapes are the public `coglet_fast_loop::watches`
serde types (`op` and `verb` are case-sensitive). See the accompanying fixture.
All observations are objects containing integer-only JSON profile values. The
example has no host kernels and rejects `Call` expressions. Names must be
nonempty, at most 64 UTF-8 bytes, and contain no control characters; proposed
actions use the `capability-name` grammar in `spec/conventions.md`.

Record index + 1 supplies deterministic logical time, step and event sequence;
the seed is always 7. The driver is observation-only with no ordinary controller
plan or fallback action. It reloads the SDK's state on every record. The real law
engine handles `times`, consecutive-false `rearm` (null means one false sample,
zero allows level-triggered repetition), `until` retirement, and one program
step per observation. Mutation records use `apply_step` in input order; expected
refusals (including pinned-rule edits/removals and missing grants) are report
entries, not malformed-input errors. Mutation records do not count as observation
ticks. A law program can itself contain rule mutations; their refusals remain in
the SDK journal records.

Watches can stage model-request records. The recorder returns local staging
success, never sends a request and never invents a reply. Pending/timeout state
is therefore the SDK's real deterministic state with an empty inbox. No real
model inference or action outcome is implied.

## Output and failure

Success writes one compact JSON object followed by a newline. Keys are sorted
recursively, arrays retain execution order. `host_records` contains `record`
(zero-based input index), `kind` (`proposed_action`, `model_request`, `journal`),
and the decoded ABI `value`. `mutations` contains recorded steps, acceptance and
nullable refusal text. `final_state` is the SDK aggregate state; `final_digest`
is its existing `State::digest()` (not a filesystem tree hash). The fixture
proposes two `fixture.stop` actions, records one pinned `unlaw` refusal, and
stages zero model requests. Replaying the same bytes yields identical output.

The example validates all structure/declarations before replay and buffers the
entire report until replay, host operations, digest and encoding succeed. Invalid
JSON/schema, unsupported kernels, invalid declarations, rule evaluation failure,
or exhausted resource limits cause nonzero exit and stderr only: no partial
success report. Output-device failures can still truncate a write, as with any
CLI; this is not a transactional filesystem publication API.

Finite example-local limits (not ABI changes):

- Input: 1 MiB read with a one-byte over-limit sentinel, at most 256 records.
- JSON: depth 32, 32,768 value nodes, 1,024 elements per array, 128 fields per
  object, 256-byte keys, 4,096-byte strings, integers only.
- At most 32 pinned rules total; unique pinned names within each rule kind.
- Each law program: 1–32 steps; watch interval: 1–1,000,000, epsilon: 0–1,000.
- Per observation: 100,000 deterministic SDK work units.
- In-memory SDK files: 4 MiB total; host records: 4,096 calls and 8 MiB encoded
  ABI payload bytes; complete encoded report including newline: at most 8 MiB.

The byte/node/depth/record limits also bound nested declarations and writable
rule accumulation. This example neither loosens the guest ABI nor changes shared
Cargo/CI files, SDK policy, grant enforcement or frozen wire contracts.

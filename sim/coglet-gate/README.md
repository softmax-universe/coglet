# Native sandbox evidence

`python/coglet_gate` implements the ADR-0019 sandbox service using the native
`cogletd`/WAMR evaluator in `coglet_sim.evaluation`. The separate Rust library
below adds local formal checks; neither service introduces a second router or
promotion database.
Run in the sim environment (`uv run --project sim --locked ...`).

## Authority boundary

**This implementation authenticates testbed artifacts; it does not qualify a
production build authority.** `BuildIssuer.fixture` always marks evidence
`fixture-only`, including the exact digest of supplied fixture provenance.
It does not assert a Git checkout built the executable, validate arbitrary
provenance as a production build statement, or authorize deployment.
`GateVerifier.verify_production` unconditionally refuses. The only admission API
is explicitly named `accept_fixture`. There is no flag to relabel a fixture as
production. M2 fixture provenance is still rejected as production authority.

Operators supply **separate** build and gate HMAC keys (at least 32 bytes each),
pin their identities and pin native tool/adapter digests independently. Nothing
loads keys, identities or binary paths from candidate/factory output. HMAC means
symmetric trust: a verifier holding the gate key can forge gate signatures, and
must be trusted as much as the sandbox issuer. This is authenticated local
storage, not public-key attestation or verification across mutually distrustful
services. Key rotation invalidates old signatures. No credentials are written
to artifacts. Code with signing keys is inside the authority boundary.

`ArtifactStore` publishes complete canonical JSON with an atomic no-replace hard
link, fsyncs file and directory, and addresses it by SHA-256 of the entire signed
envelope. Repeating the exact write is idempotent. Reads check content address,
canonical bytes, issuer, artifact kind and domain-separated HMAC. File modes are
not the security boundary; filesystem mutations are refused on read, even if an
administrator changes permissions. Authority-owned directories, challenge DB,
keys and installed Python environment must not be candidate-writable.

The service does **not** install OS isolation. Run it in an independently
restricted sandbox with no live-world bindings. Native tools use fresh private
ledgers and Python-SDK adapters. The evaluator runs the exact rewritten Wasm
bytes and independently reexecutes the native journal and the world trajectory.
Infrastructure/replay failures raise and issue no report; behavioral failures
produce authenticated rejected evidence. Cartpole must survive the configured
step horizon, Gridbot must reach its goal within that horizon, and both require
the configured minimum action count. This is fixed-point Cartpole, not Gym parity.

## Local API and exact bindings

1. Construct `Binding(coglet, repo, candidate, base, revision, rewritten_sha256)`.
   Candidate and base are full same-format Git IDs; revision is the existing
   32-hex policy revision. Repository is an opaque registry identifier, not a URL.
2. `BuildIssuer(store, build_key).fixture(binding, rewritten, provenance)` refuses
   wrong rewritten bytes and creates the immutable authenticated **testbed** build
   artifact. It does not inspect source or promote fixture provenance.
3. Construct `Suite(suite, world, seed, max_steps, minimum_actions)`. Configuration
   is closed and integer-bounded. The seed is used by **both** native guest
   scheduling and the world. Gridbot has a bounded evaluator horizon too.
4. Construct `GateService(store, build_key, gate_key, NativeTools(...))` with pinned
   absolute executable paths. Its identity covers both native binaries, adapter/
   evaluator/SDK Python source, the ABI setup fixture and Python version. This is
   not a hermetic dependency attestation; the operator owns the environment.
   Native binaries are copied privately and digest-checked before execution.
5. Construct `GateVerifier(database, store, build_key, gate_key, tools=pinned_tools)`.
   `challenge_fixture(binding, suite, build_ref)` persists a unique authenticated
   random challenge binding every field above plus exact tool identities. A
   missing tool pin is refusal, not wildcard trust. Never learn trusted pins from
   an untrusted report. Tests construct local service pins only as a test fixture.
6. `service.evaluate(work_directory, challenge, rewritten)` runs the actual native
   episode and returns an immutable evaluation reference, binding the complete
   request, build ref, tool identity, report and qualification. Callers cannot
   supply `passed` or a precomputed report to this API.
7. `verifier.accept_fixture(challenge, evaluation_ref)` authenticates both build
   and evaluation, checks exact configuration/reexecution and atomically consumes
   the exact stored challenge. Passing **and rejected** results are consumed.
   A second consumer or restart replay is refused. This is a one-use admission
   primitive, **not** the router's repeatable `GateAuthority.verify` hook.

Challenge storage is gate-only SQLite WAL/FULL; it is not promotion state and
contains no router policy tables. Protect and retain the DB: deleting/restoring
it is outside the replay threat boundary (an unknown nonce still fails closed).
No age/freshness clock is claimed here. The later router integration must retain
an admitted evidence association, pin its trusted observation clock, and enforce
policy freshness again at propose/promote/dispatch, never repeatedly consume a
nonce or treat a passing fixture report as production authority. No production
startup, capability grant, activation or `policy-v0` publication is enabled.

## Named verification

`bash sim/check-native.sh` builds the real daemon, proof executable and compiled
rewritten Rust pilot, then runs the existing native tests and
`sim/tests/test_gate_artifacts.py`. Hosted Rust CI already runs this script.

- `test_native_authenticated_gridbot_cartpole_pass_and_reject`: four real native
  episodes (both worlds pass/reject), independent replay, artifact acceptance,
  replay refusal and mutated executable refusal. Gridbot rejects a one-step
  horizon before its goal; Cartpole rejects a configured minimum action threshold
  above the observed episode count (17 required, 16 executed), not a fabricated
  instability or performance claim.
- `test_artifacts_are_content_addressed_and_tamper_refused`: immutable/idempotent
  publication and mutated authenticated build artifact refusal.
- `test_issuer_refuses_wrong_bytes_and_fixture_never_becomes_production`: exact
  bytes, no production path, even when a trusted test signer changes a label.
- `test_build_exact_binding_refuses_transfer`: target/repo/candidate/base/revision/
  executable binding matrix.
- `test_verifier_authentication_challenge_binding_and_restart_replay`: wrong key,
  wrong kind, suite/seed/config transfer, different challenge and restart replay.
- `test_invalid_bindings_and_suite_fail_closed`: closed lexical and integer bounds.

Additional negative/concurrency tests are listed in the PR with actual results.
The synthetic report in the verifier unit test is explicitly a fixture for that
trust boundary, never native execution evidence. Only the four native episodes
qualify the native evaluator claim.

## Rust formal prediction and replay gate (Loopy Slice 2)

This is a **local, in-process admission API**, not deployment authority and not a
replacement for the authenticated Python sandbox above. It does not touch
`coglet-hub`, install patches, sign production builds, grant capabilities, or
contact an adapter/provider. Runtime's existing default `device` feature is
compiled (its native-only configuration has existing unused-code warnings under
`-D warnings`), but rehearsal uses only the offline `Runtime`/`NativeEngine` path.
No external crates were added to the workspace lockfile.

### Public entry points

1. The trusted caller selects authorized recorded episodes, e.g. JSON returned by
   `coglet_trace::Store::fetch`. Create `Gate::new(Vec<Episode>)`. Each `Episode`
   contains the complete archive, declared `readings`, and additional `expected`
   rules. An empty corpus can be configured but can never issue approval. Corpus
   selection must be operator-owned, not chosen by an untrusted candidate.
2. Deserialize `prediction.json` as `prediction::TryPrediction`; its closed serde
   representation rejects unknown fields. Call `validate()` before presenting it
   to a user. Admission and rehearsal independently validate it again. It binds
   `policy_version`, nonempty `expect` rules, `within_steps` (1–10,000), and
   `max_surprise_rate` (0–999 per mille, inclusive threshold). Live-try rules are
   unconditional `Start::TryStart` rules, each with a horizon no longer than the
   try. They cannot evade checks by choosing a never-triggered condition.
3. `Gate::rehearse(wasm, &prediction)` validates/imports each archive, independently
   calls `Runtime::replay` on its baseline guest, then executes the candidate over
   the recorded input sequence using fresh `Runtime`/WAMR instances. Recomputed
   host results are never replaced with archived returns. Only a replay-private
   code/provenance overlay is retargeted; it is not exported or represented as
   production build evidence. Invalid modules, traps/aborts, compute increases over
   the baseline, changed actions/timers/LLM requests/non-code files, absent/unknown
   declared readings, and failing/inconclusive formal checks reject the rehearsal.
4. `Gate::admit_candidate(Candidate { wasm, prediction, rehearsal })` returns
   `GateVerdict::Approved(Attestation)` only with matching, successful evidence.
   Missing prediction, invalid prediction, and missing/failed rehearsal hard-reject.
   `RehearsalEvidence` is constructible only by the native rehearsal path and is
   deliberately not deserializable. Evidence cannot transfer across Wasm bytes,
   predictions or corpora. The read-only `Attestation` accessors expose SHA-256
   hashes of candidate bytes and canonical profile-CBOR prediction, corpus and
   scorecard content. This attestation is neither a signed envelope nor a remote
   verifier credential; do not accept arbitrary serialized pass flags.
5. On activation, `LiveTryStore::begin(id, prediction, initial_observation)` stores
   the immutable expectation and starting observation in a supervisor-private
   SQLite WAL/FULL database. `append` transactionally stores consecutive progress
   and its `TryResult`; `load` recovers it after restart. Stable source episode,
   step and policy identities are checked. Exact observation retries are
   idempotent; conflicting retries, gaps, episode/version changes, duplicate
   starts and progress after the horizon are refused. A gap must be reconciled
   from the original episode or treated as an interrupted try, never filled with
   a different episode or a shifted starting window. Terminal results are retained.
6. `score_live_try(&prediction, &[TraceStep])` is pure code. A completed failed
   comparison returns `TryResult::Failed(RollbackRecommendation)` without LLM or
   router availability. The recommendation contains the version and scorecard.
   The caller is responsible for delivery/deduplication and applying rollback
   through the authorized control path; this library never mutates live policy.

### Formal scoring and timing

`statements::{Reading, Fact, Rule, Statement}` are JSON/CBOR-compatible local Rust
models, not changes to frozen spec schemas. `Reading` binds a semantic name to an
RFC 6901 JSON Pointer. `Scalar` allows only signed integers, strings and booleans;
`Fact` includes the sensed value and source episode/step/pointer provenance.
Predicates support typed equality, integer bounds and integer deltas (computed in
`i128` to avoid subtraction overflow). There are no LLM calls.

`score_statements(rules, trace_slice)` returns per-rule pass/fail/not-triggered,
pending and inconclusive counts plus failed endpoint steps. A horizon N compares
the starting observation with the observation N consecutive steps later: N=1
requires two observations. `TryStart` opens once; `WhenBecomesTrue` requires a
known false predecessor; `EventChanged` deduplicates observed identifiers;
`EveryStep` opens overlapping windows. `unless_changed` readings must stay known
and unchanged throughout the window. Empty/invalid/gapped/version- or
source-switched evidence never passes. Only the committed try window is scored;
later observations cannot rescue a failure. All rules must be evaluable; among
those checks, the failed fraction must not exceed the committed per-mille limit.

Rehearsal observation pointers are rooted at
`{events, actions, timers, llm_requests, files}` from the newly executed journal;
`files` values retain the runtime archive's hex encoding. Explicit episode
readings and every rule/prediction predicate's readings are conservatively checked
on **every** replayed step, even on branches that might not use them.

**Read instrumentation limit:** the frozen ABI delivers event bytes to guest
memory; arbitrary JSON parsing/field accesses happen inside Wasm, not via host
property-read callbacks. This implementation checks all declared semantic inputs
and predicate reads, but **does not claim dynamic tracing of undeclared internal
Wasm JSON accesses**. Such tracing requires a separately qualified guest SDK or
binary instrumentation path. The current gate is conservative offline trajectory
validation, not a counterfactual world simulator: different actions reject, rather
than claiming subsequent recorded observations would follow the new action.

### Follow-up wiring and tests

A later router/promotion change must require `Gate::admit_candidate`'s
`GateVerdict::Approved(Attestation)` at the actual promotion boundary, bind it to
its trusted build/candidate identity and authorization/freshness policy, and
consume `TryResult::Failed(RollbackRecommendation)` through its sealed rollback
control path. Slice 6's `coglet-types::RollbackRequest`/`GateAttestation` envelopes
are intentionally neither defined nor depended on here. Merely linking this
crate does not enforce the gate in the existing router.

The Rust integration tests run under default features, so the existing
`scripts/ci/cargo-test --workspace` discovers them without a feature/ignored-test
escape hatch. WAT is compiled with the already-locked `wat` crate; real native
baselines are recorded from those guests, then replayed against passing, trapping,
changed-action and compute-regressing candidates. No binary fixture regeneration
or Rust-to-Wasm toolchain install is needed. Run:

```sh
cargo fmt --all -- --check
cargo clippy -p coglet-gate --all-targets --locked -j 8 -- -D warnings
cargo test --locked -p coglet-gate -j 8
```

The Python implementation is unchanged; its separate native qualification command
remains `bash sim/check-native.sh`.

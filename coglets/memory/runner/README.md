# Trusted-local compiled-memory runner: bounded query gate

Normal-build standalone library (`coglet-memory-runner`), independent workspace and
lockfile. Composes **production** `coglet_hub::Store::memory_*` with real
`coglet_runtime::RuntimeService` + `NativeEngine`; no runtime→hub dependency, root
workspace edit, second DB, new RPC, guest/index schema or ABI change.

## Exact supported product boundary

**One immutable query + imported corpus per fresh memory target.** `QueryPlan::prepare`
rebuilds all initial data/events/effects, admits only ABI 1.0, no capabilities or
ordinary subscriptions, and requires the embedding's exact approved guest digest.
Its input template supplies compiled code/build provenance, target and engine
identity, not arbitrary initial private state. The canonical fixed inbox has one
query; no local writes, subsequent queries/corpus mutation, code updates, transfer,
sync, or custody-reset API. Repeating `query` or reopening the same plan only
freshly reauthorizes/materializes the retained result; it never executes again.
A new intent cannot borrow the target's existing custody. This is intentionally a
finite continuation gate, not a general memory daemon or full ADR-0048 acceptance.

`TrustedLocal` is a non-serializable, privately constructed capability distinct
from audience/target/actor strings. Its **unsafe** constructor is the explicit
trusted-embedding boundary: the embedding MUST independently authenticate a LOCAL
administrator, bind Witness to the authenticated audience, and own/protect the WAL
and Store. Safe actor strings cannot create the token (two compile-fail doctests).
This library does not itself authenticate OS peers and exposes **no CLI, socket or
remote receiver**. It must not be wrapped in an unauthenticated JSON service.
Existing shared Authority enrollment/delegation and exact private grants are still
checked by Store; possessing the token does not bypass those checks.

All `clock` callbacks are trusted host observations (`Option<u64>` Unix seconds),
never request/guest-supplied time or a source clock. Production embedding must
provide its trusted clock. Fixture values 10–100 are explicit synthetic test
controls only; tests do not claim these values authenticate anyone. Missing time,
rollback, deadline, expired/replaced/revoked grants and foreign audience refuse.

## Durable custody ordering

1. Check actual Authority + exact private grants for **all** mounted seed records
   and the entire existing target dependency union. Commit additions before any
   runtime WAL/readable-byte installation. Retain exact admitted query and immutable
   imported record metadata in the sole `kernel.db`.
2. Append `scoped_memory_runtime` sequence 0 (initial-install pending), atomically
   with metadata-only audit. It binds the exact original intent/authority/private
   grant pins and configuration, filesystem and complete trace digests. Create the
   WAL with `create_new`; never adopt a preexisting WAL under newly created custody.
   Open the actual RuntimeService, validate the actual initial trace and commit
   sequence 1 (installed). A crash/failure in between stays closed.
3. Before guest mutation, freshly recheck custody and current authority, compare
   actual runtime snapshot/trace, and durably append sequence 2 (step pending) with
   atomic audit. Only then instantiate/run NativeEngine through `run_next`.
4. Require committed journal/no host-effect calls, validate the complete runtime
   trace through `Runtime::import_trace`, and append sequence 3 (completed exact
   snapshot/trace) with fresh authority and atomic audit. Unknown/aborted results,
   post-step policy loss or SQL failure leave pending custody; **no retry/reset or
   automatic reconciliation is offered**. This deliberately favors denial over
   repeating uncertain execution.
5. Before reading private candidates, freshly check full custody, actual trace and
   current authority again. Resolve exact IDs/revisions against admitted records;
   pass exact source/text-digest metadata to existing `memory_materialize`. Text
   cloning happens only inside its writer-fenced callback, with fresh full-union
   checks before/after and committed audit before return. At most eight texts of at
   most 2,048 bytes: the count is refused by both `Index::query` and this runner's result
   parser (unit-tested), the per-text size by the imported `Index` and `QueryPlan::prepare`;
   candidate JSON is bounded to 65,536 bytes. `LocalRecord`'s `Debug` never prints text.
   Returned `LocalRecord` is **local-only**,
   not a network/provider lease.

The four custody rows are append-only with UPDATE/DELETE/REPLACE refusal triggers,
independent of recursive-trigger PRAGMA; every observation validates the complete
contiguous prefix. Initial pins must remain identical through installation/begin;
completion keeps the exact configuration/intent while retaining the new snapshot
and complete trace cutoff. Fresh Store checks hold an IMMEDIATE transaction.

Reopen first authenticates and checks retained metadata, denying missing/pending or
stale custody **before opening the runtime WAL**. It then opens RuntimeService
exclusively and compares configuration/snapshot/trace. A consistently rolled-back
runtime that independently opens is rejected by the newer Store cutoff. Both
memory-file loss or inconsistent runtime state also refuse. WAL and SQLite are
**not** claimed to be one transaction; whole-Store+WAL rollback resistance is absent.
No raw WAL, trace, logs, state, debug/manage, provider/cache, archive/shadow export or
network adapter is exposed by Runner. Other independent unrestricted runtime APIs
are not magically protected; do not mount private targets into those entrypoints.
`create` refuses an occupied runtime path before any custody is written; the Store's
custody table is recreated empty by `Store::open` if dropped (out of the stated threat
model: whole-Store loss/rollback is not resisted, and a missing table plus missing WAL
could permit re-admission of the identical intent; not exercised). The runner trusts the guest's
candidate selection among already authorized corpus records (modified guests are out of scope).

## Actual compiled integration tests

`tests/compiled.rs` (real qualified memory Wasm, WAMR, RuntimeService WAL, independent
Store connections; native lifetimes serialized before constructing deadlines):

| Named test | Scope |
|---|---|
| `compiled_query_authorized_reopens_retries_and_independently_replays` | Exact synthetic text, nonzero native compute, one committed record despite retry/reopen, independent `Runtime::replay` with fresh NativeEngine; replayed **output hash** equals the committed record's output hash (final filesystem hash is not separately compared) |
| `compiled_query_refuses_foreign_missing_and_stale_before_wal_creation` | Hidden nonmatching foreign dependency denies whole query; truly unprovisioned scope grant and stale source generation; no WAL created |
| `compiled_query_stale_grant_pins_clock_and_pre_step_revocation_refuse` | Independent revoke/replacement after install, absent/rollback clock; zero runtime records before denial; restart retains stale-pin refusal |
| `compiled_query_revoke_expiry_and_foreign_audience_refuse_after_real_step_and_restart` | Committed compiled positive then foreign audience, expiry, independent revoke, reopen refusal; unchanged runtime WAL |
| `compiled_query_consistent_runtime_rollback_and_missing_custody_deny` | Authentic completed WAL reopens at clock 20 (positive control); restoring the complete initial WAL (independent RuntimeService control opens) is then refused at clock 21, above every committed clock, with exactly `runtime custody mismatch` (mutation-checked: removing the pin comparison fails this test); a dropped custody table denies reopen, and `create` is refused only because the runtime file already exists (occupied-path precheck, backed by `create_new`), not by Store custody |
| `compiled_query_store_denies_before_runtime_bytes_are_opened` | Positive reopen, then independent revoke and a garbage WAL: reopen is denied by the Store (not a runtime error) and the WAL bytes are untouched |
| `compiled_query_authority_loss_at_every_clock_boundary_fails_closed` | Authority lost at each of the six clock samples in `query` (four revocations outside, two expired deadlines inside `memory_materialize`): error, expected WAL record count and custody sequence, no publication audit row |
| `compiled_query_stray_runtime_file_does_not_burn_target_and_bounds_hold` | A pre-existing runtime path is refused before the sequence-0 reserve, leaving no custody; same target then works; planning refuses limit 9 and a 2,049-byte record (2,048 accepted) |
| `compiled_query_inconsistent_runtime_snapshot_denies_reopen` | Both guest files removed in a real durable state frame, reopen denied |
| `compiled_query_pending_complete_audit_failure_fences_reopen` | Real compiled commit followed by injected Store completion-audit failure; pending survives independent reopen; immutable trigger controls |
| `compiled_query_begin_audit_failure_has_no_runtime_mutation` | Atomic begin/audit rollback, byte-identical WAL; remove fault then authorized compiled positive |

No historical RED is invented: implementation preceded these new integration
tests; their first executed six-test run was green. Later additions also passed.
This is component/integration qualification, not OS-process SIGKILL recovery,
malicious-program noninterference, authenticated receiver or deployment proof.

## Reproduction

From repository root, preserve the original qualified artifact and use only the
runner's private writable target:

```sh
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
export CARGO_TARGET_DIR=/absolute/private/m1b2-runner-target
export COGLET_MEMORY_WASM=/absolute/qualified/coglet_memory_guest.wasm
cargo +1.100.0 test --offline --locked --manifest-path coglets/memory/runner/Cargo.toml
cargo +1.100.0 clippy --offline --locked --manifest-path coglets/memory/runner/Cargo.toml --all-targets -- -D warnings
cargo +1.100.0 fmt --manifest-path coglets/memory/runner/Cargo.toml -- --check
cargo +1.100.0 test --offline --locked -p coglet-hub --test memory_boundary
cargo +1.100.0 test --offline --locked -p coglet-hub --lib memory_boundary
cargo +1.100.0 clippy --offline --locked -p coglet-hub --all-targets -- -D warnings
```

Native-engine-only dependency builds currently emit pre-existing runtime dead-code/
unused-import warnings; runner/hub strict Clippy selectors do not suppress these
and pass for selected packages. Do not claim dependency-wide `-D warnings` coverage.
Full workspace/conformance/hosted CI and original M1b.2 gateway, vault, canary, sync,
deploy, installed-byte, private route and same-card review gates remain outstanding.

## Read-only source sync (`sync::fetch`)

Fetch-only adapter for classified imported records (ADR-0048 `brain_sync_never_pushes`).
Fetches one exact `refs/heads/<branch>` by explicit URL into a private local mirror ref
(`refs/coglet-sync/head`); the mirror never holds a remote and the module has no push,
remote-config or upstream write API. Git runs with a cleared environment, no
system/global config, hooks, credential helper or prompts, a `file`/`https`-only
protocol allowlist and a hard deadline. URLs with userinfo/query/fragment, option-like
branches, symlink/submodule tree entries and over-bound records/corpora are refused.
Records are `Origin::Imported` with the trusted `SourceBinding` owner/scope/generation;
Store authority still applies when they are admitted through `QueryPlan`. Test:
`cargo test --locked -j2 --test sync` (synthetic upstream; independently reopened refs
and whole-repository byte fingerprint unchanged across success, restart and fault
paths; a real-push positive control proves the fingerprint detects writes). No
credential, private-content or dispatch-credential path is implemented here.

# Factory DB guest and runtime qualification — in progress

ABI 1.1 is explicitly opted in (ADR-0035). Plain ABI 1.0 loaders still reject
`coglet_v0.db`. The borrowed runtime service path now executes DB steps, publishes
full-state decisions through the WAL, and replays recorded DB results offline.
**Milestone D is not yet qualified or landed:** hosted exact-head required CI,
and final independent review remain gates. No live deployment,
production operator-approval adapter or external dispatcher is certified here.

## Repository and schema

- Portable schema source `migrations/0001.sql`: objects, relations, semantic
  events, work_queue, outbox and schema_migrations. Semantic JSON is opaque text;
  outbox payloads retain canonical profile-CBOR identity. No guest SQL or DDL.
- Repository `get_object`, `query_objects`, `get_relations`, `create_object`,
  optimistic `update_object`, `append_event`, and dedicated `enqueue_outbox`.
  Replies are provisional until host step completion; propagate every error.
- Bounded pages retain host revision and authenticated opaque cursor. Application
  ULIDs use supplied timestamp/entropy; ABI action/correlation IDs remain
  32-lowercase-hex. No ambient time/randomness, LLM or executive.
- `factory.inspect` reads one object. `factory.transact` is a deterministic probe,
  not a product executive: supplied IDs/time select get/query/relations, optimistic
  update, semantic event append and outbox enqueue in one host step. Its payload
  reports bounded first-page peer/relation counts, not exhaustive scan totals.

## Bounded trusted-local tickets

`src/tickets.rs` adds a private work record, not the DRAFT ticket wire protocol.
The embedding supplies an authenticated immutable inbox event `factory.ticket`;
there is no new router method, grant, provider API or raw network guest import.
The protected `factory-ticket-authority` policy object contains a JSON array of
allowed source identities. The event source must equal the envelope owner;
an unlisted source cannot create, mutate, or read tickets. Model decisions and
the generic transaction probe cannot mutate ticket custody or its source policy.

Required invariants:
- Admission, phase changes and original `(source, seq)` receipts commit with the
  enclosing DB/journal step before the host starts the corresponding effect.
- Submit retries preserve the original owner, target/base, goal and deadline.
  Conflicting event-ID reuse, skipped/repeated phases and terminal rewrites refuse.
- Only `queued -> building -> gate_running -> done/failed` is supported. Expiry
  fails closed on further work; no paid work, budget renewal, amendments,
  cancellation, subscriptions or migration authority is implied.
- A done record pins candidate/proposal/report bytes. It is descriptive custody,
  not native evaluation, human consent, a signature, or permission to deploy.
  The protected issuer and original live Optimizer authority must independently
  validate exact committed completion and native evidence before any patch.

Suggested mechanism: store bounded typed records in the existing objects table,
read the exact owner/ticket row after COMMIT, and pass it to the protected local
issuer. The source policy is embedding configuration, never a caller credential.
The default-off router `optimizer-operator` feature supplies `LocalFactoryGuest`
and `FactoryCompletionIssuer`. The local adapter uses the existing immutable
inbox and real runtime DB/WAL path, recovers mutation identities and source
sequences from that inbox, and returns the exact committed guest event receipt.
Result reads are fresh observations; mutation retries retain their original
identity. An admitted-but-not-cut read resumes its original inbox message across
reopen; cached receipt reads still require current source-policy permission.
Admission is bounded to 1 MiB/1,024 inbox messages and 32 guest steps
per command; exceeding a bound refuses rather than pruning custody.

The protected issuer is configured before evaluation with exact Factory code,
manifest, authenticated source, original request and ticket ceilings. It reads
the reconciled committed ticket itself, checks current source policy and exact
native reports/proposal, and only then signs and consumes the original pending
Operator. Factory completion never fabricates human approval or promotes code.

Explicit native tests are
`optimizer_factory_guest_result_approval_and_installed_patch`,
`optimizer_factory_ticket_probation_and_automatic_rollback`,
`committed_factory_issuer_refuses_foreign_unfinished_and_expired_work_before_key_use`
and `factory_local_transport_reads_current_state_and_reconciles_original_receipt`.
The transport also checks
`factory_local_transport_recovers_admitted_read_and_mutation_before_segment_cut`
and `factory_local_transport_refuses_cached_receipt_after_source_revocation`.
The required R3 publication inventory explicitly selects both native loop tests
and the protected issuer controls under `r3-qualification`; ordinary local runs
without that feature must explicitly select their ignored native-tool tests.
The rollback composition starts a new ticketed turn after the initial healthy
native LKG is stable, retains the original boot-aware source across cold receiver
lifetimes, faults the installed successor through its actual native compute
budget, and lets Kernel select/sign/apply the retained reverse code tree under
that same ticket. It neither rearms a consumed gate nor undoes private data.

Tests still use explicit migration/source-policy/approval provisioning. This is
a bounded trusted-local library composition, not a hosted ticket endpoint,
autonomous source generator, paid build worker, durable reconstruction of lost
Operator authority, Mac/remote embedding or physical-output qualification.

## FSF-3 patch-only engineering service

The host's opt-in `patch-only` feature exposes `PatchOnly::handle`: authenticated
`ticket.submit` engineering requests return `ticket.result` with a compiled,
unsigned Candidate only after the existing Builder and native offline Gate pass.
Protected source/profile/corpus pins cannot be selected by requests; no live body,
manage client, signer, provider or dispatcher enters this service. Exact retries
retain terminal results within its bounded session; durable restart custody stays
with the embedding. This does not change the private guest/executive protocol,
generate source, qualify installed R3, or run a fresh-world simulator: acceptance
uses real WAMR recorded-input rehearsal, including isolated motor-action emission.
Run `cargo test --locked --manifest-path coglets/factory/Cargo.toml --test fsf_patch_only`.

## Actual runtime tests

From repository root, with the pinned toolchain and CMake installed:

```sh
rustup target add wasm32-unknown-unknown
cargo test --locked -p coglet-runtime --features native-engine \
  --test factory_database --test database_service -- --test-threads=1
```

`real_wamr_runs_actual_factory_guest_end_to_end` compiles this Rust guest for
`wasm32-unknown-unknown` with a 16 MiB maximum, checks that imports are exclusively
`coglet_v0.*` (no WASI), and applies the existing NaN-canonicalization qualification
rewrite. It uses the real Factory catalog and host-approved migration flow,
including snapshot, isolated trial restore and code/schema compatibility pins.
The migration runner owns `schema_migrations`; the test omits that table's DDL
from the portable schema source before submitting the migration.

`mock_runs_factory_repository_against_real_database_host` runs the same
`factory::wake` via native mock imports against real SQLite, not canned replies.
Both tests assert read-derived outbox payloads, exact mixed DB/log call order,
committed SQL rows, whole-unit rollback after a duplicate semantic event,
durable reopen/continuation, and offline guest replay with the DB file deleted.
Operator approval/restore verifiers are explicit test fixtures. Application rows
and relations are host-provisioned test setup; this is not a deployment service.
The build is cached per test binary in `target/factory-unknown`.

`database_service` separately exercises real/mock marker-present/absent recovery
without guest execution, inaccessible-DB holds, exact WAL publication and
recorded-result replay with missing/extra/changed-call and poison controls.
Both adapters now also exercise WAL-safe backup, isolated restore, missing
reference refusal and actual recorded-result guest replay. Exact Factory records
roundtrip through 0.2 archives. The full eight-case frozen wire corpus passes
locally on both adapters; see the detailed
[requirement matrix](../../crates/coglet-runtime/DATABASE_QUALIFICATION.md).
This is not a hosted exact-head CI or final milestone acceptance claim.

## Supplemental guest transport checks

```sh
bash coglets/factory/check.sh
```

This existing script runs SDK/native repository tests and lint, then builds a
bounded `wasm32-wasip1` reactor for a **test-only Python Wasmtime/SQLite
transport**. That path remains supplemental: it does not qualify production
WASI admission, authorization, recovery or dispatch. The runtime test above
instead uses a no-WASI guest without widening any engine import allowlist.

The script additionally invokes `crates/coglet-runtime/tools/check-database.py`:
real/mock native runtime, DB recovery/backup and all frozen wire cases. The
existing required Rust job already invokes this owned script. Its historical
workflow step label still says supplemental; no workflow file was edited here.

## Remaining milestone D gates

- Run the wired qualification checks on the eventual PR's exact head in hosted CI.
- Obtain independent exact-head approval, green required CI and merge the one D
  PR. No ADR-0013 gate is waived. External dispatch remains Factory Phase 2.

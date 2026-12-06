# Trusted-local compiled-memory runner: bounded query gate

Local child completion now has immutable original receipt persistence and
current-authority reconciliation in Store (`docs/work-child-custody.md`). This
metadata seam does not retain a native runtime owner or authorize provider use,
private results, installed routing or Work success. A distinct `*_retained` entry
now returns `MemoryChildRuntime<ProtectedRoot>` with the actual completed service
and continuously held namespace lease; receipt lookup cannot recreate it.
Its supplied-transaction current check observes the actual private service between
fresh original receipt/full-union/independent-clock checks. It has no result or
execution accessor and still does not authorize provider/transport use.
The child install/run
callbacks receive same-writer checks after blocking preparation, including
native engine construction, and before actual guest execution/replay.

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
query, optionally preceded by at most eight trusted-local writes
(`QueryPlan::prepare_with_writes`); no later writes, subsequent queries/corpus mutation,
code updates, transfer, sync, or custody-reset API.

**Trusted-local writes.** Each `LocalWriteInput` (original operation ID, `Local`-origin
record, expected revision) requires the `TrustedLocal` capability and is admitted by
`Store::memory_write_admit` in the sole Store, after intent admission and BEFORE the
sequence-0 runtime reserve, so no write byte reaches the WAL unadmitted. Store checks
current Authority and the actor's current grant for the record's source, and requires
the record provenance to equal the exact provisioned `SourceBinding` (owner, scope and
generation are compared, never adopted). Per record ID the source binding is immutable
(imported IDs cannot be rewritten as local, a local ID cannot move source), the
revision is a CAS against the latest retained revision (`expected == latest`,
`revision == latest + 1`), and the target must not yet have runtime custody. The
original operation ID is immutable (`scoped_memory_writes`, append-only triggers):
an identical retry re-authorizes without new rows; any changed field, actor or
witness is refused. The written source joins the target dependency union, so a local
summary cannot outlive the authority of any dependency the target read. The guest
applies writes in inbox order in the same single step as the query; the intent's
command digest binds every command in order (query-only plans keep the old digest).
Limitation: write authority reuses the actor's current `Purpose::Query` grant for the
source, and Store does not classify a binding as local versus imported; the
`TrustedLocal` embedding chooses which provisioned source receives administrator
writes. Direct-Store negatives cover unbound, bound-but-ungranted, revoked and
relabelled-owner written sources. Repeating `query` or reopening the same plan only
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

## Actor-authorized execution amendment (ADR-0048/0051)

`QueryPlan::prepare_actor` and `Runner::{create_actor,reopen_actor,query_actor}`
provide a distinct scoped-actor entry path; they never construct `TrustedLocal`.
The embedding must independently authenticate the supplied Witness. Each write
also pins its exact `Purpose::Write` grant generation, separate from Query and
ProviderDisclosure. Store admits the write receipt before any WAL byte exists,
then the real compiled guest applies it under the existing unresolved-before-step
custody fence. Reopen and execution recheck current write authority. A revoked or
replaced Write grant refuses entry even while Query authority stays valid.

Actor input cannot import arbitrary data under Query authority. Every imported
seed record must match exact independently retained metadata (including its text
digest); only the trusted importer/admin path can establish those records. Actor
mode and write-grant generations are included in the runtime configuration pin,
so actor reopen cannot adopt an administrator WAL. All returned records remain
local-only: no method here authorizes a peering reply or provider disclosure.

This section's original entry path is the finite, single-step runner (epoch 0).
Persistent continuation is below; neither is a long-lived memory daemon.

### Persistent actor commands (continuation epochs)

`Runner::{continue_actor, reopen_continuation}` with `ContinuationRequest` run a
LATER write*/query batch on the SAME target and Store custody. `write_receipts()`
returns the Store's immutable original-operation-ID receipts (grant generation,
expiry, delegation, digest). `epoch()` is 0 for the original plan.

Mechanism and why: the runtime exposes no public way to append inbox rows or wakes
to a live, unsealed WAL (`seal_boundary` ends the trace; receiver/`hub.inbox` is
`pub(crate)`/device-only). So each batch is a NEW runtime epoch (its own WAL path,
`next_wal` must not exist) whose initial files are the previous epoch's verified
final files (`output_hash` equals the Store-pinned snapshot, and the previous epoch
was custody-checked and observed immediately before) plus the full prior inbox and
only the new wakes. The compiled guest's own cursor, persisted index and original
IDs continue; the host does not re-derive any guest effect, it only resolves the
guest's candidate IDs against known records (host `Index` mirror validates requests
only). Nothing mints `TrustedLocal`; administrator plans and runners are refused.

Store (`memory_boundary/epoch_custody.rs`, new append-only `scoped_memory_epochs`
table, update/delete/replace triggers; epoch-0 `scoped_memory_runtime` untouched):
reserve/installed/begin/complete per epoch >= 1, each entry bound to the epoch's own
admitted intent, exact runtime configuration, and the previous epoch's exact FINAL
pin (`parent`). Epochs are strictly sequential (no skip, one open epoch, no reset),
intents are never reused across epochs, fresh Query authority is checked at every
boundary, pending custody blocks both new writes and new epochs. Later writes use
`Store::memory_actor_epoch_admit`: all Write-grant/binding/CAS checks, revisions,
original-ID receipts, audits and next-epoch reserve commit in ONE Immediate
transaction. A denied sibling, stale historical parent or reserve-audit failure
rolls back the entire batch. `memory_actor_continuation_write_admit` is lookup-only
for an already retained receipt, with fresh independent Write-grant checks; a new
ID refuses outside the atomic batch. The original `memory_actor_write_admit` still
refuses new revisions once custody exists. No wildcard variant.

Limitations: restart recovery requires the caller to re-supply the same requests
(chain reopen epoch 0, 1, ...) because the runner keeps no durable request journal;
each historical intent must still be live when reopening/continuing its epoch, so
this is a bounded multi-command chain, not yet indefinite long-lived session memory.
Each epoch carries the full retained files,
so per-epoch cost grows with state (index/inbox bounds still apply, 1,024 epochs
max); WAL+SQLite are not one transaction and whole-Store+WAL rollback is not
resisted; results stay local-only; not an authenticated receiver, voice path,
provider/peer disclosure, or full-app acceptance.

Named tests (`tests/support/actor_persist.rs`, real compiled guest, WAMR):
`compiled_actor_persistent_commands_share_custody_reopen_and_replay` (3 epochs: CAS
update + new note + query, then query-only seeing guest-persisted state; receipts;
retry and full-chain reopen never re-execute, WAL bytes unchanged; append-only
triggers; independent `Runtime::replay` of every epoch WAL),
`compiled_actor_continuation_refuses_unauthorized_or_inconsistent_batches`,
`compiled_actor_continuation_revocation_and_changed_request_never_enter_guest`,
`compiled_actor_continuation_changed_request_or_foreign_audience_refuses_reopen`.
Mutation-checked: removing the parent-final-pin check fails the first refusal test.

## Atomic epoch-zero compiled entry (not historical session recovery)

`Runner::create_actor_atomic` is distinct from the unchanged legacy entries.
It accepts only a validated actor epoch-zero plan with no parent and checks the
exact target and unoccupied WAL path. A canonical version-1 command envelope
retains the complete setup/corpus/records/writes, Write generations, dependency
union, guest/index bytes and **original finite intent**. The new session intent
hashes that envelope, avoiding a digest cycle. Logical command and preparation
payloads are each bounded to 8 MiB; this is not a parser peak-allocation bound.

`Store::memory_actor_session_admit_records` checks current full-union Query
permission and exact independently retained imported metadata in the same
Immediate transaction as all Write grants/receipts, dependency additions,
command capsule, session metadata and runtime reservation. A denied second
write or audit failure rolls back the entire admission. It never imports seed
metadata, admits a separate seed intent, or commits individual writes first.
The original metadata-only Store method remains compatible.

Then `Preparation::encode` of the exact admitted plan/receipts is retained as the
second immutable prepared row **before** WAL creation. Subsequent installation,
begin, complete, query and original-live reopen use existing compiled Runner
gates. Preparation/installation failure may leave pending Store custody but no
usable runtime; there is no repair/adoption or old-ID renewal. The embedding can
retain the initial `Preparation` returned alongside the runner and its opaque
in-memory pin to reopen the same immutable plan. There is deliberately no raw
preparation accessor on Runner (including later continuation runners).
No raw loader, pin restoration or historical capsule permission
is added. The caller must exclusively own and protect the WAL and parent under
the existing embedding boundary; no protected-directory qualification is claimed.

Named real compiled-guest selector:
`atomic_entry::compiled_actor_atomic_entry_rolls_back_batch_and_preserves_live_reopen_replay`
covers two writes, second-grant denial, second-write audit failure, forged seed
metadata, successful query, retained exact prepared bytes, completed retry/reopen
without WAL mutation, independent native replay and expired-original denial.
This is a bounded prerequisite only: **M1b live remains unmet**, not a long-lived
historical session owner, private transport/provider admission or full-app proof.

## Completed session owner (trusted-local; not peering/provider qualification)

`session::Session` is a distinct Unix-only owner for NEW actor commands over
completed history. It does not relax `Runner` or `memory_capsule_*` original-live
checks. `create` executes atomic epoch zero and returns only local results and a
`SessionHead`. `open` retains no old plan or preparation; `advance` requires a new
ID/deadline and exact completed head, and executes that command's own compiled
query. Historical Write receipts are integrity evidence only; new writes still
require their own current exact Write grants and full-union Write permission.

Before historical bytes, the sole Store checks current entire-union Query
permission and proposed new dependencies, fresh ID disjointness, authenticated
actor/target bindings and every complete contiguous session/custody row. It
returns opaque `CompletedEpoch` values (no caller constructor/Deserialize).
Preparation restoration compares their exact retained command, preparation,
configuration, guest, receipts, records and initial runtime pins; each historical
WAL is independently validated against its completed snapshot/trace, without
executing any old guest step. Successor setup is derived from verified final files
and the full inbox/cursor; retained successor commands must also match that
lineage. Fresh checks precede each mount, follow observation, and precede the
existing single-transaction successor admission. Missing, pending, begun or
uncertain work refuses the chain; no fallback, repair or old-ID resume exists.

`ProtectedRoot::open` is deliberately unsafe: the authenticated local embedding
must provision an effective-UID-owned 0700 root under trusted nonreplaceable
parents, exclude unsafe ACLs/hostile same-UID or root writers, and require every
writer to honor the permanent exclusive lease. The root retains its directory
and lease descriptors, checks path/inode identity, and derives target/epoch WAL
basenames internally. WAL leaves must be private regular unaliased files. These
checks do not secure an attacker-writable ancestor namespace. Legacy arbitrary
WAL paths are not adopted into this owner; rollout uses an isolated new target.

`RuntimeService::open_completed` and `DurableStore::open_completed` use an
existing-only read-only descriptor, with Unix no-follow/nonblocking opens and
regular-file classification. Empty/torn history refuses instead of truncating;
normalization/migration/initialization requiring a write fails on the read-only
descriptor. Ordinary `open` recovery behavior is unchanged. The runtime API does
not itself authenticate private read authority; Session supplies that fence.

Named compiled controls are in `tests/support/session_history.rs` and the strict
checker inventory: fresh-process expired-history/new-query/independent replay;
current-union authorization before historical bytes; corrupt/uncertain history;
protected owner and expiry during history. Actual process-death and remaining
race/quota/privacy controls must be exercised before qualification. This module
is not an authenticated remote receiver, a provider disclosure lease, or M1b
live deployment/restart/app acceptance. Private guards remain closed.

## Prepared-plan integrity codec (not session recovery)

`preparation::Preparation` is a normal-build, integrity-only prerequisite for a
future session owner. It encodes every `QueryPlan` field, exact retained actor
write receipts, and a target/epoch-derived WAL **basename** in a version-1
canonical JSON envelope. Binary fields use lowercase hex, not JSON integer
arrays. The entire encoded payload is bounded to 8 MiB. Decode requires an
opaque `PreparationPin` issued only by encoding an already valid actor plan;
its private fields and lack of Deserialize prevent caller-supplied hashes from
becoming an unchecked QueryPlan constructor. Read-only accessors expose its
payload/configuration/guest/target/epoch/parent/slot values. There is deliberately
no serialized-pin restoration API yet. A future sole-Store loader must establish
trusted pin custody before adding one. Decode rejects altered bytes and checks
canonical encoding, runtime setup/index and write receipt digests/bindings.
Debug is redacted. It performs no Store observations, filesystem access, native
guest execution, admission, or publication. The pin is integrity metadata, never
authority, and the codec does not establish that receipts are retained in Store
or that any guest step completed.

The embedding must authorize the current entire dependency union **before loading
private bytes**; decoding is not that fence. A future session owner must retain
this prepared payload linked to the exact atomic `memory_actor_session_admit`
command/session reservation and recheck current authority after observations.
The atomic epoch-zero entry above supplies the finite admission-command and
prepared-row integration. The codec itself supplies no historical capsule reads,
protected runtime-directory ownership, completed history recovery, or command B
after A expiry. In particular it adds no
`ignore_expiry` mode: restored plans still encounter every existing finite
Runner original-live Query/Write check. Never use the derived basename to adopt
an occupied WAL or infer permission to open one.

`preparation::compiled_actor_preparation_roundtrip_preserves_live_gates_and_replay`
uses the real qualified guest: canonical round-trip, original receipt preservation,
unchanged completed-WAL retry/reopen, independent native replay, altered payload
and host-mirror refusal, payload bounds, bad/missing receipts, administrator-plan
refusal, and expired-original-ID denial with unchanged WAL. Compile-fail API
controls reject deserializing a pin or changing a cloned pin's digest.
This is codec/finite-runner proof, not historical session recovery qualification.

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
| `memory_query_refuses_authorized_id_and_summary_laundering` | **ID-selection half.** Compiled guest reads a second, non-matching granted dependency and returns only the otherwise authorized ID; after an independent revoke of the hidden dependency the same completed query, reopen and a successor corpus with the hidden record deleted (new operation ID/query, fresh WAL) all refuse with zero further publication audits and no new intent row. Attribution control: re-granting only the hidden dependency lets the successor pass union/admission (one new intent row) before one-runtime-per-target custody refuses. An isolated target that never read the dependency succeeds. **Local-summary half:** a trusted-local summary written under the administrator's own provisioned local source into a target whose union includes the hidden dependency is returned while authorized; revoking the hidden dependency denies the summary query and its reopen with zero further publication audits |
| `memory_write_requires_local_admin_and_preserves_provenance` | Eight negatives refused before any WAL byte, write row or custody row: ungranted local source, relabelled owner, relabelled scope, stale generation, unbound source, imported origin, imported-ID overwrite, revoked grant. Positive compiled write+query returns the note with exactly the provisioned binding retained. Original-ID identical retry adds no row; changed digest or source under the same ID refused; any new write after runtime custody refused. Restart returns the identical result; revoking the local source denies query and reopen with no publication. Store revision CAS refuses wrong/skipped revisions; before custody, an imported ID cannot be rewritten as local and a local ID cannot move to another source, with positive controls admitting exactly two writes. Mutation-checked: removing the binding check or the CAS each fails this test |
| `memory_write_journals_only_own_data` | Injected audit failure on the second of two writes rolls back that write (one write row, one record revision) and installs no WAL; identical original-ID retry after repair succeeds. One committed step with no host calls applies create+update and returns revision 2 text alongside the unchanged imported record; every initial file (code, provenance, imported seed, inbox) is byte-identical after the step and only `/data/memory-state.json` and `/data/memory-candidates.json` change; independent `Runtime::replay` with a fresh NativeEngine reproduces the output hash |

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

The `brain_sync_retention_fixture` example is synthetic-only test support for the
runtime's explicit `configured_compiled_product_with_current_memory_git_retention`
selector (see `crates/coglet-hub/README.md` for the two-binary setup). It uses a
fixed public local corpus, exercises this production fetch-only adapter, and scans
all raw/decompressed Git bytes before/after packing with the gateway's synthetic
canary supplied on stdin. It is not an authenticated administrator CLI, a real
brain sync, a memory export lease, or native product log qualification.
Full memory authority/privacy is not implied by the following finite gate.

### Required hosted standalone native gate

`rust-core` now runs `python3 coglets/memory/check.py --out ABS_NEW_DIRECTORY`
(unfiltered, outside workspace quarantine). It builds a fresh bounded guest,
keeps pristine bytes, qualifies a separate copy exactly once, and uses those
same qualified bytes for all 14 production runner `compiled` selectors,
`brain_sync_never_pushes` over real synthetic read-only Git, and both standalone
native guest/recovery targets. The checker lists each complete target first,
then requires every exact inventoried name to execute successfully, with zero
ignored, failed or filtered cases. It also checks host/runner strict Clippy and
formatting. `python3 coglets/memory/test_check.py` tests the report refusals.

The hosted artifact retains source SHA/run/attempt, toolchain, all four lockfiles,
pristine/qualified Wasm hashes and raw build/list/execution logs. A local manifest
is explicitly `hosted:false`; a hosted manifest requires a clean selected checkout.
These per-run build hashes do not replace the separately reviewed immutable
synthetic guest pin or claim cross-checkout reproducibility. This finite CI gate
does not qualify an authenticated memory service, configured gateway daemon,
private-data operation, live deployment or complete M1b.2 acceptance.

Full workspace/conformance/hosted CI and original M1b.2 gateway, vault, canary, sync,
deploy, installed-byte, private route and same-card review gates remain outstanding.

## Trusted-local Work executor

`Session::{create_work, advance_work}` compose the retained WorkRouter request
with actor-session admission. `WorkEntry::authenticated` is an unsafe embedding
boundary: authenticate the local consumer independently, pin the approved guest,
protect the Store/root, and provide trusted current peering authority and clocks.
No request JSON authenticates a Witness. No transport driver uses this API.

The sole Store Immediate writer commits the unique Work attempt, exact immutable
request/link/private-class/Witness/intent/session binding, all actor writes,
command capsule/runtime reservation, assignment and audits together. Only a new
admission returns `MemoryAttempt` (neither Clone nor serializable); installation
consumes it before preparation or WAL creation. Identical retries cannot mint a
new capability, and legacy atomic admission/reopen cannot adopt Work custody.
A durable unresolved begin precedes the guest; a second writer transaction holds
current route/Query/Write authority across the one local guest step and completion.
Every final trusted clock sample rechecks private authority, not merely the Work
route. Final Work success validates full completed custody and commits its terminal
under the same writer; a previously released completed-check is not a return fence.
`MemoryFinish::Executed` checks the retained exact new Write set as well as Query;
`Reconciled` preserves Query-only historical read semantics, never renewing Write.
Failure or process death leaves pending custody, never a resumable attempt.

`recover_work` requires the exact original ID/request and current original-live
Query authority, full completed Store custody and a matching read-only completed
WAL (snapshot and trace). It never creates an engine, replays, repairs a WAL or
completes a missing Store runtime transition. Matching completed evidence can
finish missing Work completion metadata after a lost reply. Only a static local
completion summary is retained; private records are returned locally, not queued
for a peer/provider. Existing private transport/provider guards remain closed.

Focused controls are `work_memory_executor.rs` in the hub tests and
`work_executor::compiled_work_new_attempt_completed_original_id_read_only_recovery`
in the runner. The latter seeds already-received synthetic Work custody; it does
not qualify remote private admission, a daemon or the complete fault matrix.

## Explicit aborted-head recovery (offline local administrator)

`Session::recover_aborted` is separate from retry/reopen and successful Work
reconciliation. It accepts a fresh `SessionRequest` fence over the exact pending
head reservation, with current whole-union Query authority. It validates the
entire prepared-command lineage, independently imports every read-only WAL trace,
and accepts ONLY a single `aborted` step with equal input/output filesystem hashes
and no effects. Missing/torn/corrupt/committed/uncertain WALs refuse unchanged.
Work-managed attempts are deliberately refused (their independent custody is not
reconciled by this tool). Original intent expiry is never renewed or ignored by
any original-live API.

The sole Store atomically appends the terminal pin plus an immutable
`scoped_memory_aborted_v1` marker and metadata-only audit. Original admission,
write operation IDs/receipts, configuration, identity and WAL bytes remain exact.
The marker explicitly means NON-COMMITTED; legacy execute/check and successful
original-result recovery refuse it. Fresh session commands may follow it. Their
files/index/cursor are the verified rolled-back state; failed inbox rows are
removed only in the NEW epoch, so they cannot be replayed by the fresh guest.
Failed record revisions remain reserved in Store: use new record IDs rather than
trying to recycle an aborted write's ID/revision. This bounded fix does not add
revision compensation or general crash repair.

`Session::advance_with_write_budget` explicitly selects `memory-write-2b-v1` for a
NEW epoch (`QueryPlan::with_representative_write_budget` also permits explicit
selection before a NEW epoch-zero admission): compute 2,000,000,000 cumulative WAMR units, other bounds unchanged
(5 seconds, 256 pages, 16 events, 16,000,000 host bytes). The named policy and
exact parent configuration digest are included in the new command/configuration
pin. Ordinary `advance` retains inherited policy. Historical configurations are
never silently edited. This budget is bounded and must be qualified against the
deployment's representative write workload; it is not a promise that every legal
maximum corpus fits.

Offline CLI (service stopped; same protected directory lease as the service):

```
memory-session recover-aborted /absolute/kernel.db /absolute/protected-root /absolute/admin.json
```

`admin.json` must be effective-UID-owned, private 0600, regular/unaliased, <=64 KiB,
and opened without following symlinks. Protect its parent namespace and ACLs too;
exclude hostile same-UID/root writers. It is authenticated LOCAL administrator
configuration, NEVER an unauthenticated remote request. Exact fields:
`hub`, `device`, `target`, `actor`, `ticket` (optional), `grant` (shared Authority
Grant), `delegation_generation`, `approved_guest` (deployment artifact digest),
`recovery_id` (fresh correlation ID), `deadline_unix_s`, `epoch`, `reservation`
(the pending head's exact RuntimePin). CLI uses trusted system time and prints
only the recovered head/pin. Provision current Authority/private Query grants
through the existing authenticated administration path; the CLI never mints one.
Resume service using the returned terminal head and opt into the named write
policy for new writes. Do not alter retained budget rows or delete old WALs.

Regression selector:
`compiled_session_aborted_head_recovery_preserves_receipts_and_wal_then_advances`.
## Independently authenticated child Work entry (inactive)

Required invariant: original parent Work and independently granted child keep
separate Witnesses/targets/command IDs and runtime logical clocks. Both grant
checks use one trusted Unix observation at the sole Store/Authority receiver,
retaining its existing global rollback fence. The child's logical deadline and
per-role logical high-water are durable in the original Store.

Suggested mechanism: `session::ChildWorkEntry` is an unsafe authenticated-local
embedding boundary. `execute_initial` runs fresh recall/ask memory children;
`execute_remember_initial` is a typed ONE-write planner with NO query command.
Original remember is never rewritten into ask. Existing public QueryPlan
constructors retain their previous command/configuration bytes. Preparation/WAL
install and compiled step/full-WAL replay/completion hold the same IMMEDIATE
writer as both current Witness checks. Installation consumes live execution
custody and returns a move-only installed owner; run consumes it. Failed install
or completion never produces a retry capability. Raw public capsule/runtime,
materialization and historical-session entry points reject child-owned targets;
legacy continuation cannot adopt their old commands or mount their WALs.

The compatibility entry returns ONLY `()`; its distinct `*_retained` variant
returns the private move-only current-runtime owner described above. Neither
returns result text, candidates, an executable Session or parent success. No installed service calls it. Fresh epoch-zero
proof is not preserved installed-session continuation, native fast-loop,
provider/disclosure union, authenticated receipt join, remote request admission,
hosted rollout or full ask/remember/recall acceptance. Existing private/provider
and direct-success guards remain closed. Existing installed roots cannot be
reset or adopted by this fresh entry.

### Completed history under a fresh child command (inactive)

Required invariant: an independently current NEW parent and NEW child command
must authorize the entire retained dependency union. Old completed commands,
deadlines and Write grants are integrity evidence, not renewed effect leases.
Keep original target/manifest/guest/Session/head/code/seed/WAL bytes. A pending,
begun, aborted or uncertain command cannot be retried or adopted through this API.

Suggested mechanism: `ChildWorkEntry::execute_continuation` composes completed
history loading, local derivation and fresh admission in ONE Store writer. A
supplied transaction-local checker resamples both receiving clocks before each
historical WAL mount/replay and after blocking WAL open/engine preparation.
Every old epoch is opened existing-only/read-only and independently compiled-
replayed against its original pin. New epoch installation uses exclusive creation.

The historical grammar accepts an exact write-only remember batch (one original
write ID, no query row) or an exact query batch with its original optional writes.
It validates the complete canonical suffix at the original inbox base, including
IDs, source, index, sequence, text, record and revision. Counting a remember as
`writes + 1` would invent a query and corrupt the retained cursor; the count is
instead derived from that exact batch. A distinct new recall/ask appends only its
own query and preserves the old write and guest cursor. Further recall/ask epochs
reconstruct the full lineage. The old Write grant may expire/be revoked, but the
fresh Query union must remain live. A new remember continuation instead requires
exactly one `ActorWriteInput`, empty query and zero limit. Its own current exact
Write grant/full Write union and full Query union including its new source are
checked before loading history and at every supplied checker call. Its exact
proposed metadata is bound before reading and compared with the derived plan
before atomic admission. It appends just its own write and advances the real
cursor by one; no hidden query, historical write retry or grant inheritance.
Following recall/ask epochs validate this write-only lineage without reauthorizing
historical Write grants. All original WALs remain byte-identical.

`compiled_child_continuation_preserves_write_only_history`
exercises real compiled remember -> recall -> ask with old Write revoked and old
deadline expired, unchanged old WALs/code/seed, one write receipt and no parent
completion. The refusal matrix runs both query-shaped and write-only predecessors.
The three `compiled_child_remember_continuation_*` controls exercise the new
write-only command, independent new-source Query/Write authority, old full-union
Write revocation, exact grammar, original-ID refusal and prehistory/per-callback
expiry. Grammar-only unit tests are not authority/native proof. Original local
receipts/current-runtime owners do not confer private result export, finite parent
join, provider authority, installed callers or private-service qualification.

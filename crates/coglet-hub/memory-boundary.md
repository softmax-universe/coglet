# Scoped-memory sole-Store production slice (ADR-0048)

`coglet_hub::memory_boundary` is built normally, without a feature flag or runtime
dependency. `Store::open` initializes its custody in the existing `kernel.db`.
Most rows are metadata; the explicit replay-capsule layer below is private storage.
The separately documented
[`coglets/memory/runner`](../../coglets/memory/runner/README.md) now composes this
production API with RuntimeService for a bounded single-query trusted-local target.
It is **not full M1b.2 acceptance or a private runtime/export route**.

## Administrative entrypoint

The existing `serve` AF_UNIX operator Service accepts three closed local operations:

* `memory.source.bind`: params are `SourceBinding` (`source`, `target`, `owner`,
  `scope`, nonzero uint64 `generation`). Owner/scope/target/generation are immutable
  for that source identity. There is no owner transfer or source-generation update.
* `memory.grant.provision`: params are `AccessGrant` (`source`: exact nested
  binding, `actor`, `purpose`, nonzero `generation`, `expires_unix_s`).
* `memory.grant.revoke`: the same closed shape, explicitly `expires_unix_s: 0`
  and a strictly higher generation; a retained tombstone prevents old-generation
  provisioning. Identical configuration retries do not renew expiry.

Purpose is either `{"kind":"query"}` or
`{"kind":"provider-disclosure","provider":"EXACT_OPAQUE_PROVIDER"}`.
Opaque source/owner/scope/provider references allow 1–128 ASCII alphanumeric or
`._:-` bytes, with no wildcard. Target/actor use the existing ID grammar.

Authentication is the existing OS peer UID and trusted startup `Provisioning`,
never a JSON administrator actor, target enrollment, or a private-audience grant.
The trusted operator actor remains audit metadata. No remote hub method or frozen
wire change is added. Configuration effect, terminal receipt and audit use the
**exact** existing `operator_finish` IMMEDIATE transaction; storage failures retain
queued retryable custody. Permission refusals are not substituted for SQL errors.

Startup `operator.memory_sources` defaults to empty. Each entry must explicitly
provide `source` (the whole exact binding), `operations` (the allowed subset of
these three operations), and `grants` (exact `actor`, `purpose`, and
`max_expires_unix_s`). Operations must also be enabled in global `operations`.
No source policy, operation or audience ceiling means no admission. Duplicate
source ceilings are invalid. At most 256 source policies, three operations and
256 audiences per source are accepted. Startup policy is only an administrative
ceiling: it never recreates durable source/grant permission on restart.

## Trusted runner library

* `memory_append_dependencies` checks current shared Authority and exact private
  purpose grants for the entire existing union **plus** proposed additions, then
  durably appends before returning. The outer runner must call it BEFORE installing
  any readable bytes. Union entries are never narrowed, including after code cuts,
  result selection, record changes, grant replacement or restart.
* `memory_admit` retains exact Authority witness (hub/device/target, original
  actor/optional ticket, exact Grant and delegation generation), immutable intent
  digests, original absolute deadline, purpose, union and private-grant pins.
  Absent tickets are omitted. Identical retries freshly authorize; a changed union,
  grant generation, command, corpus, witness or deadline cannot renew old work.
* `memory_retain_record` retains immutable imported ID/revision/source/text-digest
  metadata, with original source identity pinned across revisions. It neither
  installs text nor exposes guest `memory.write` or update/CAS semantics.
* `memory_publication` freshly observes original authority and pins. Its returned
  metadata is **not** a permission lease to disclose later.
* `memory_materialize` checks full union and exact retained candidates before a
  trusted synchronous local materialization callback, resamples current authority
  and time afterward, then commits metadata-only audit before returning its result.
  SQL writer ownership spans all checks and callback. The callback must not do I/O,
  await, call Authority/Store, or disclose anything. At most 256 candidates, no
  repeated record IDs. Materialization/result-byte quotas remain the outer runner's
  responsibility. This API does not retain result bytes or a runtime snapshot.
* `memory_fence_source` is irreversible trusted-local library administration;
  there is no socket source-fence operation or transfer API in this slice.

All authorization observations reserve the SQL writer before the first read,
intersect `Authority::authorize_runtime_in` in that transaction, fail closed on
missing/rollback time and advance a durable high-water mark on every committed
observation, including identical retries and final publication. Clock rollback,
DELETE and INSERT OR REPLACE are fenced; reopening missing/corrupt clock custody
fails instead of recreating a zero floor. uint64 values are
retained losslessly as canonical decimal TEXT columns or serialized decimal JSON
within TEXT bodies; no SQLite signed-integer conversion/u32 truncation is used.
Immutable tables fence UPDATE, DELETE and INSERT OR REPLACE independently of the
connection's recursive-trigger PRAGMA, including explicit rowid collisions
whose named keys all differ. Additive rowid INSERT triggers are installed on reopen
without rewriting retained rows. Required scoped-memory custody writes check exactly
one affected row; a trigger-suppressed write is unavailable and rolls back its whole
transaction, including audit and clock advance. Unchanged retries first establish
matching retained evidence and do not require a new mutation. The Store component
controls `session_suppressed_custody_insert_rolls_back_and_exact_retry_recovers`,
`session_suppressed_preparation_and_lifecycle_keep_original_retry`, and
`session_custody_rejects_rowid_replace_without_named_key_collision` exercise these
faults, original-ID repair through independent reopen, and byte-preserving upgrades.
They are not compiled execution, WorkRouter admission or private export qualification.
Source and record generation are distinct
from corpus revision and grant generation. Source-generation changes require a
new source identity and never erase historical target dependencies.

## Bounded replay capsules (Store component only)

[ADR-0048 Amendment B](../../docs/adr/0048-scoped-memory-query-boundary.md#amendment-b-bounded-private-replay-custody-and-fresh-command-recovery)
permits private command/preparation custody in this same Store. The normal-build
`memory_capsule_admit` API atomically retains an original Query intent, its exact
opaque command bytes, approved guest digest and a maximum preparation reservation.
The trusted embedding is responsible for canonical command encoding, approving
that guest and appending every corresponding dependency BEFORE retention. Store
checks current full-union Query authority and command SHA-256; a capsule is not
itself a new way to authenticate a caller or classify private data.

`memory_capsule_prepare` retains a second immutable BLOB, linked to admission and
its exact configuration digest. No serialization through a JSON integer array.
Each BLOB is 1 byte..8 MiB; the sum of command bytes plus actual prepared bytes (or the
full 8 MiB reservation when absent) is at most 128 MiB/target and 512 MiB/Store.
Unfulfilled reservations never expire; no automatic deletion. Admission also
bounds row work to 1,025 commands/target and 65,536/Store. Capacity is checked
under the Immediate writer fence before consuming an ID, across independent
connections. A prepared row replaces only its own reservation in accounting; it
cannot expand beyond that reserved maximum. These are logical payload/row bounds,
not physical SQLite file-size or parser-allocation bounds. Owner storage and
SQLite sidecar protections remain mandatory.

`memory_capsule_read` and `memory_capsule_read_prepared` require the ORIGINAL live
intent and exact original current authority/union/grant pins BEFORE reading the
BLOB, verify exact content/link/configuration digests, resample trusted time after
allocation, and commit metadata-only audit before returning a local `Capsule`.
Debug is redacted; no Serialize implementation. A returned value is no permission
to export, await, call a provider, resume a step or adopt a WAL. Audit failure
returns no bytes. Existing metadata-only IDs cannot acquire capsules retroactively.
UPDATE, DELETE and REPLACE are independently fenced. No automatic legacy adoption.

The capsule APIs alone have NO historical-recovery API, session head,
compiled runner integration, runtime state transition, receiver, service or remote
transport. In particular, a new ID cannot read an old capsule through these APIs,
and expiry/replacement continues to deny the old ID. The approved complete-state
successor exception requires its own distinct runner/custody integration and
compiled recovery/replay/race/canary qualification before private use. Store tests
are not that qualification; every existing private route remains closed.

## Completed continuation metadata (integrity only)

Before admitting new actor continuation writes or reserving the next epoch, the
same Immediate transaction validates the entire started history: exactly four
base rows, then contiguous epochs 1..=N (N <= 1,024), each with exactly sequences
0..3. Every row has valid pin digests, one exact original admitted Query body,
constant per-epoch configuration and unchanged reserve/install/begin pins. Every
continuation parent equals the validated previous final pin; intent IDs cannot
repeat. New reservations must be precisely N+1. Earlier corruption, missing
admission, gaps, extra rows and unfinished epochs deny even when the latest final
row is plausible. Epoch configurations may differ. The traversal retains at most
one four-row continuation group plus bounded intent IDs; row count is bounded,
not historical JSON body allocation or SQLite physical file size.

This private transaction helper establishes metadata integrity only. It does not
read capsules/WALs, validate guest state or write receipts, authorize a historical
mount, or renew old authority. Current full-union authority still precedes the
helper in the calling APIs, and existing original-ID read/publication/reopen
expiry rules are unchanged. Existing write-receipt lookup is not a new write and
retains its existing independent authority checks. No schema, RPC or private
transport route is added by that helper. It alone is not atomic session admission
or compiled recovery qualification.

## Atomic actor-session metadata admission

`Store::memory_actor_session_admit(witness, intent, session, bytes, writes, now)`
binds an immutable `ActorSession` (epoch, exact parent, runtime reservation pin,
approved guest digest) and original Query witness/body, command capsule plus
preparation allowance, at most eight actor writes/receipts, runtime reservation
and metadata-only audits in one Immediate transaction. It uses private transaction
helpers, never independently committing public APIs. Epoch zero has no parent;
continuations require complete contiguous custody and its exact previous final
pin. The append-only session rows derive the head; no mutable head pointer exists.
The 1,024-continuation bound and existing capsule quotas remain in force.

Current full-union Query authority (including proposed write sources) and separate
full-union Write authority are required. A new session cannot adopt an existing
intent, write receipt or runtime. Exact retries recheck original Query/Write pins,
deadline, descriptor, capsule and receipts without applying effects or reserving
again; changed IDs/metadata, stale parents and corrupt/missing custody refuse.
UPDATE, DELETE and INSERT OR REPLACE cannot mutate session rows. Any storage or
audit failure rolls back writes, dependency additions, capsule capacity, intent,
reservation, session and clock together, including no-write admissions.

This is bounded Store component proof, not a historical capsule/WAL read or mount,
compiled recovery, authenticated service, provider or deployment qualification.
A new no-write command may bind completed historical metadata after old admission
expiry, but cannot read old capsule bytes or renew/materialize the original ID.
`tests/memory_boundary/actor_session.rs` uses real Authority and public Store APIs
for rollback at each late boundary, independent competing/identical admissions,
unchanged retry/reopen, grant replacement/revoke/expiry, full-union purpose checks,
stale parents, metadata-only adoption, immutable SQL custody and corruption.

## Proof and remaining gaps

`tests/memory_boundary.rs` exercises real public production Store APIs with
legitimately provisioned shared Authority, independent connections, near-uint64
values, exact provider positive/wrong-provider controls, retained dependency union,
immutable source/record/intent custody, generation replacement/revoke, Pending
publication followed by revoke and reopen, publication rollback/expiry, exact
candidate metadata and audit/storage rollback. Internal tests exercise Deferred
stale-WAL upgrade refusal, a SQLite busy callback proving independent revoke is
pending behind a held writer, and atomic grant/history/clock rollback.
`tests/memory_operator.rs` uses the real local socket for positive, retries,
ceiling/actor-spoof refusals and audit-failure queued recovery; its explicit ignored
privileged selector actually runs a root subprocess and then an authorized service
UID positive control. Default ignored status is not privileged proof.

The existing `scoped-memory-fixture` compiled guest still uses its separate
**test-only** runner/schema; it has NOT been relabeled as this production API.
The normal-build standalone runner now exercises real compiled query execution,
Store runtime pins, immutable pre-readable union and WAL-reopen refusal for one
immutable query/corpus per target. Its explicit unsafe trusted-embedding contract
is not an OS-authenticated receiver. Generic multi-query scheduling, pending-attempt
reconciliation, authenticated ingress, local-write execution/revisions,
real read-only sync, malicious guests, provider/cache dispatch and every
manage/debug/read/status/receipt/error/trace/archive/shadow export remain unwired.
Neither API returns network-ready private bytes or enables an unsupported export.
There is no transport per-Poll/reset integration, deployment, vault/provider call,
backup/restore/replay artifact qualification, or whole-Store rollback resistance.
Do not mount private data into existing synthetic/unrestricted paths.
## New-command completed history (trusted local)

`memory_session_history`/`memory_session_check` use `SessionRequest` (new ID,
exclusive deadline, exact completed `SessionHead`, bounded proposed additions).
Current entire-union Query authority precedes history access; all epochs,
including HEAD, must be complete. Returned `CompletedEpoch` has private fields,
no Deserialize/constructor/content Debug and no continuing disclosure authority.
It binds original command, prepared BLOB, session/configuration/guest, exact
retained write receipts and final runtime pin. Historical Write authority is not
renewed or required; new writes still enter the existing atomic session admission.
These methods perform no runtime mount, execution, transport or provider call.
Original-live capsule/runtime APIs remain unchanged. The separate compiled
memory Session owner supplies protected WAL mounting and new-command execution;
Store-only checks do not qualify that owner or a live deployment.

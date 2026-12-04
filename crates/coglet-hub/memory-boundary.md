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
connection's recursive-trigger PRAGMA. Source and record generation are distinct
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

This component deliberately has NO historical-recovery API, session head,
compiled runner integration, runtime state transition, receiver, service or remote
transport. In particular, a new ID cannot read an old capsule through these APIs,
and expiry/replacement continues to deny the old ID. The approved complete-state
successor exception requires its own distinct runner/custody integration and
compiled recovery/replay/race/canary qualification before private use. Store tests
are not that qualification; every existing private route remains closed.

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

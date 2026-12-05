# ADR-0048: Scoped memory at the trusted local disclosure boundary

- Status: Proposed
- Date: 2026-11-29
- Authors: Baby Bear Coglet M1b.2 owner
- Related PR: This ADR's accepting PR
- Supersedes / superseded by: Supplements ADR-0038; does not enable transfers

## Context

The approved Baby Bear migration requires a reusable memory guest, full-text
query over a read-only synced corpus, guest-local writes, and current owner/scope
checks before disclosure. Product catalogs, prompts and guests remain in Baby
Bear under ADR-0022. Qualification needs synthetic fixtures only.

At baseline `add1c5819f3d35997e9bbc8341596330f8f18f37`, `sdk/memory` implements
bounded `{id,text}` JSONL and token-overlap scoring, neither FTS nor authorization.
The reviewed BB shadow guest reads `/code/memory/seed.jsonl`. The existing database
catalog is not an FTS interface, and general daemon database admission is fenced.
The frozen operation catalog has no memory host import or synchronous guest read
RPC. ADR-0038 distinguishes private-source ownership and actor authorization;
its speech transfer contract does not define a generic person/scope memory API.
The M1b.1 synthetic `debug.read` fixture is not private-export qualification.

Therefore the missing authority/provenance/publication boundary requires an
explicit decision before implementation, not owner fields added to the scorer.

## Decision

### Repository and ABI

Generic indexing, memory guest and runner live in Coglet. Product data conversion,
requests, catalogs, prompts and immutable pins remain in Baby Bear. Preserve the
reviewed BB fixture; do not silently substitute a newly built guest.

Use ordinary journaled `/data`, read-only `/code`, and recorded inbox boundaries.
No new hub RPC, reserved runtime event, synchronous guest import, database
capability or implicit wire grant. Generic runner command data is a trusted-local
contract, not a remotely callable authorization API. A future inter-host memory
protocol requires its own reviewed contract.

Select a bounded deterministic inverted full-text index in guest-owned `/data`:
ASCII-alphanumeric terms, ASCII lowercase, AND of unique query terms, results
ordered by opaque record ID. This is full-text term lookup, not SQLite FTS5,
overlap scoring, SQL, phrase search, stemming or floating relevance ranking.
Publish fixed record/text/query/term/posting/index/result/work bounds and an index
version; malformed, unsupported and over-limit input refuses atomically.

`memory.write` mutates only local corpus/index through normal transactional guest
writes. No host path, network target or upstream repository parameter. Imported
and local records have distinct immutable provenance; local writes cannot relabel
or overwrite imported IDs. Writes never grant export permission.

Current ABI manifests are 1.0/1.1. Preserve general database-admission refusal and
the historical ABI-0.2 boundary; do not enable either to get FTS. Guest-local term
indexing does not add database imports or change the typed SQL catalog.

### Sole Store, provenance and authority

The runner embeds beside the existing router Kernel. Administrative callers must
already be authenticated through the trusted-local administrative boundary. An
actor string, signature, enrollment or target-device grant cannot authenticate
the operator or authorize a private audience.

Keep source bindings, exact access grants, query intents, result provenance and
metadata-only audit in the **existing hub Store**, never a second ownership or
promotion database. Existing Authority identity/delegation checks stay necessary
but insufficient. If policy installation needs shared Authority updates, use its
caller-owned transaction seam; do not nest independently committing writes.

Each indexed record retains immutable `(record_id, record_revision, source_id,
source_generation, owner_principal, scope, text_digest)`. `owner_principal` is an
opaque data-owner reference, not the executing coglet. It is provisioned by the
local administrator, never inferred from speaker labels, paths or contents. A
source binding pins that owner, scope and memory target. Import must match it
exactly; unknown provenance, revision conflicts and missing bindings deny. Git
commit custody is not private audience authorization.

The first implementation supports **no owner transfer**. Source-owner bindings
are immutable. Revocation fences a source; re-import never changes its owner or
renews a grant. Future transfer needs a separately reviewed contract consistent
with ADR-0038, not an accidental implementation of its speech saga.

Separately provision exact authenticated actor-to-owner/scope grants, target and
source-generation restrictions, purpose (`query`, separately `provider-disclosure`
for an exact configured provider), monotonic grant generation and expiry. Reject
wildcards and generation reuse. Persist revocation/anti-rollback fences in the
same Store. Restart cannot recover permission from startup JSON or renew expiry.
Missing/current-time failure, rollback, stale generation, unknown classification
and a fenced source deny without revealing content or existence. A mutex alone
cannot enforce this across independent Store connections.

### Trusted dependency custody and local writes

Select conservative **target-wide dependency tracking**, not guest-declared taint.
The trusted runner durably accumulates the union of every source/owner/scope/
generation made guest-readable, including the entire mounted corpus, persistent
state and prior private inputs, in that target's existing Store custody. Append
this union **before** installing corresponding readable bytes or admitting the
step; an interrupted install may over-classify and deny, never under-classify.
On startup, bind runtime snapshot/trace identity to the retained dependency set;
missing or inconsistent custody denies all private execution/disclosure. The
runtime WAL and Store are not claimed to be one transaction. Neither guest output,
abort, record deletion, code cut nor restart can narrow the accumulated set.
No automatic declassification/GC is selected; a genuinely isolated new target is
required to start with a narrower readable corpus. A corpus revision or new grant
cannot erase historical dependencies.

Every query admission and final publication must authorize **that full union**,
not just the returned records. If one readable dependency is foreign, missing,
stale, fenced or unauthorized for the purpose, deny the whole query. Candidate
validation remains necessary but insufficient: this union check prevents a
modified guest encoding a foreign fact by choosing between two authorized IDs,
or laundering a summary into an otherwise authorized local record. Provider and
other export paths use the same independently retained dependency set; guest
labels can add restrictions but cannot subtract them.

For this first implementation, `memory.write` is **trusted-local administrator
only**, not an actor-granted remote operation (except the separate,
explicitly granted entry point in Amendment A). The operator is authenticated at
the existing local administrative boundary. Admission binds immutable source,
owner/scope, target, current source/grant generation, original correlation and
content digest. The runner assigns provenance from provisioned source bindings
plus the full target dependency union; neither caller nor guest may choose a
less restrictive classification. Missing/stale bindings refuse before installing
bytes. Updates preserve owner/source identity and inherited dependencies, require
exact expected record revision, and allocate a strictly newer revision. Duplicate
IDs return the same retained receipt for identical intent; conflicting reuse
refuses. A revoked/fenced source during a write blocks new admission. An already
admitted local computation may commit private `/data`, but revocation prevents
publishing its receipt/content through fresh disclosure checks. Local commit is
not export permission. No upstream write or owner change is admitted.

### Admission, computation and final disclosure

1. Authenticate the caller through existing session/local authority. Bind target,
   actor, optional ticket and original correlation. Omit absent tickets. Never
   trust a caller-supplied owner or another asserted actor.
2. In serialized Store admission, intersect current enrollment/delegation, source
   bindings and exact actor/owner/scope grants. Pin generations, original deadline
   and corpus revision in the durable query intent. Missing authority denies
   before guest work. Duplicate IDs require identical intents; conflicting reuse
   refuses rather than remapping history to another query/owner/corpus.
3. Execute the deterministic guest index against that corpus. Return bounded
   candidate IDs/revisions **only to the trusted runner**. Treat candidates as
   untrusted lookups, not grants. Do not disclose IDs, counts, snippets or private
   timing details directly to the caller. Unauthorized and absent items use the
   same bounded non-disclosing refusal.
4. Immediately before response materialization, freshly recheck all current
   authority and original provenance through the sole Store. Resolve exact
   candidate ID/revision/text digest against admitted records. Serialize final
   publication with policy changes, respecting existing State→boundary lock order;
   never hold Store/Authority locks across network waiting. A cached fetched string
   cannot survive revocation as a disclosure lease.
5. Recheck before each async transport poll and after Pending wakes; cancel/reset
   transport-owned buffers via the existing guard. Original-ID retries reauthorize
   disclosure without re-running providers or renewing deadlines. If the existing
   transport cannot preserve this fence, private output stays disabled on it.

A source generation is not a corpus revision. A new Git commit does not renew a
grant, and a new grant does not authorize old-owner records. Revoke/expire while
query work is blocked and independently opened Store connections must see the
same denial. Return results only when every requested scope is authorized; do
not leak hidden hit counts or partial refusals. A modified guest returning a
foreign record ID must not widen the runner's output authority.

### Derived data and non-query exports

Carry the union of original source/owner/scope/generation provenance into memory
replies, fast-loop state, pending LLM intents and receipts. A summary is not
declassification. Mixed archives require authority for every contributing private
binding; unknown provenance denies the entire export. Historical traces are not
rewritten to retrofit access.

Memory in an LLM prompt is a disclosure. At committed `llm.complete` dispatch,
recheck explicit `provider-disclosure` permission for the exact configured
provider, including cache hits and after setup waits. Query permission alone is
insufficient. Keep subscription-pool-first, no automatic paid fallback/retry,
bounded exposure and original-receipt uncertainty reconciliation.

The same gate covers manage/debug aliases, reads, log tails, status, step,
receipts, trace/archive export, errors and shadow readback. No private target
uses the unrestricted synthetic M1b.1 read fixture. Existing normative manage
migration/ADR-0038 qualification limits remain; this ADR cannot declare them
complete. Backup is separately authorized administrator custody on encrypted
storage, never automatic live activation or a rollback of external effects.
Offline replay has no provider/export adapters.

### Read-only sync and rollout

The host-only sync adapter fetches one pinned repository identity and validates
an exact commit/content manifest. Resolve credentials at dispatch; no credentials
in URLs, config, corpus, WAL, logs, traces or Git. Import only explicitly
classified brain/household records, never mini-side health/mail/location or
per-person stores. Unknown classification refuses import.

Expose no push operation or arbitrary Git-command entrypoint. Qualify with a
real local repository/transport and independently reopened upstream refs/objects:
sync plus `memory.write` cannot mutate upstream. A fake named `fetch` proves no
such property.

Native remains default. Default CI uses synthetic data and TCP provider fakes,
never private downloads or paid calls. This ADR enables no service deployment,
installed-byte claim, private route or ABI fence bypass. The original deployment
owner retains authenticated live pool/vault qualification.

### Amendment A: actor-authorized scoped `memory.write` admission (peered Face)

Owner approval (David) extends this ADR and ADR-0051 in the same cohesive PR for
explicitly granted, scoped, actor-authorized memory writes by an enrolled peer
(for example Face). It supersedes the administrator-only rule above **only for
the new Store entry point below**; the administrator entry point
(`memory_write_admit`) is unchanged and MUST NOT be invoked on behalf of an
actor. No wire, hub RPC, ABI, runner or transport is added or changed: this
amendment defines a Store contract. A remote transport, Face wiring and the
ADR-0051 `remember` tool each still require their own reviewed implementation
and independent security review; this text does not claim any is qualified.

**Authority.** A write is authorized only by a trusted-local-installed exact
`Purpose::Write` access grant, provisioned through the existing administrator
path (`memory_provision_grant`/`memory_revoke_grant`). `Write` is a distinct
purpose: `Query` and `ProviderDisclosure` grants never authorize a write, and a
`Write` grant never authorizes any query, dependency append, record retention,
publication, runtime custody or provider disclosure (each denies `Write`). The
grant pins exactly: actor, source id, owner, scope, target, source generation,
grant generation and absolute expiry (exclusive). Wildcards and empty or
non-opaque identifiers are invalid at provisioning and admission; grant
generations are strictly monotonic with revocation tombstones (existing rules).
Nothing here mints, upgrades or deserializes a trusted-local capability: the
caller supplies the same `Witness` as for query admission, which only the
authenticated outer runner may build from existing Authority state. The actor
is always `witness.scope.actor`, never a request field.

**Admission** (`Store::memory_actor_write_admit(witness, ActorWrite, now)`)
runs in ONE immediate SQLite transaction containing the persistent clock
advance, authorization, state change, receipt and audit row; any failure,
including audit insertion, rolls back all of it. It requires: a current
monotonic time (missing or rolled-back time denies); current Authority
enrollment, scope and delegation; the exact provisioned, unfenced source binding
for `record.source`; a current unexpired unrevoked `Write` grant for that actor
on that source whose generation equals the request's pinned `grant_generation`;
and a current `Write` grant for that actor on **every** source already in the
target's dependency union. A target whose union holds any source the actor cannot
write is mixed-audience and refuses whole: no partial write, and the receipt
names only the written record. Provision one target per audience.

**Record rules.** Provenance is immutable per record ID across both write paths
and imports. Updates require `expected_revision` equal to the current latest
revision (absent for creation) and the new revision exactly latest+1 (starting
at 1; no skip, no overflow). Only the text digest is admitted. The record's
source joins the target dependency union in the same transaction, before any
guest-readable bytes can exist. As with the administrator path, a target with
runtime custody refuses new writes (installed bytes are pinned), and a target is
bounded to 65,536 records.

**Receipts and retries.** The original operation ID is immutable per target and
shared by both write paths. The `WriteReceipt` (actor, record, expected
revision, grant generation and expiry, delegation generation, original admission
time, SHA-256 digest of those fields) is retained in the existing immutable
`scoped_memory_writes` custody. An identical retry that still passes every
current check returns the retained receipt unchanged and adds only an audit row.
Any different field, actor, witness or grant pin under the same ID, or reuse
across the administrator and actor paths, is refused. A retry after revocation,
expiry, a fenced source or a replacement grant generation is refused: an
original ID cannot renew, relabel or disclose a denied write. The receipt is
admission evidence, not an export lease; queries still run the full-union fence.

**Audit.** Metadata only (method, target, operation id, actor, source id, record
id, revision, grant generation, outcome `admitted`/`retained`); never text,
digests or owner/scope labels. Refusals roll back and leave no row; a denial
audit would need a second, non-atomic commit and is not claimed.

**Verification (implemented by focused Store tests, independent connections on a
real on-disk database).** `memory_actor_write_admits_receipts_audits_and_retries_identically`,
`memory_actor_write_requires_write_purpose_and_write_grants_authorize_no_reads`,
`memory_actor_write_rejects_foreign_scope_source_generation_and_actor`,
`memory_actor_write_rejects_wildcards_and_malformed_input`,
`memory_actor_write_denies_expired_revoked_fenced_and_clockless`,
`memory_actor_write_conflicting_id_reuse_and_revision_cas`,
`memory_actor_write_refuses_mixed_audience_target_and_runtime_custody`,
`memory_actor_write_is_atomic_under_audit_failure`. They do not qualify a remote
transport, authenticated receiver, Face or the compiled runner. Merge still
requires independent exact-head security review and required CI.

### Amendment B: bounded private replay custody and fresh-command recovery

The approved hosted-runtime implementation may retain private replay capsules in
the **existing sole local Store**, under the same owner-controlled storage and
sidecar protections as its private runtime records. This amends the metadata-only
command-retention boundary, not the metadata-only audit rule. Capsules may contain
canonical command payloads, prepared setup, private record text and validation
index state. They are immutable integrity-pinned data, never authorization. No
second database, upstream push, automatic deletion, new key, external disclosure,
rollback resistance or physical SQLite file-size ceiling is implied.

Hard logical limits are **8 MiB per capsule, 256 MiB per target and 512 MiB across
the Store, including outstanding reservations**. Admission reserves capacity for
both the admitted command and its maximum prepared capsule **before consuming a
permanent command ID**, in the same Immediate transaction as intent and audit.
Prepared setup is a second immutable row linked to the admitted capsule; it never
rewrites the admission. Once that row commits, its actual payload length replaces
the reserved allowance for accounting. Unfulfilled reservations remain charged;
no timeout, failed step, restart or expired grant releases them. Retained history
is not deleted to make room. Refuse at capacity without consuming the new ID.
Retain the 1,024-continuation-epoch bound and guest/index bounds; this is bounded
custody, not an indefinite-runtime claim.

The target allowance is increased from the original 128 MiB to 256 MiB: the
representative hosted workload retains approximately 16 MiB of actual command
and prepared payload per epoch, exhausting the old allowance after eight epochs.
This explicitly changes only the target logical-byte allowance, not its accounting
semantics. The 512 MiB Store ceiling, 8 MiB capsule ceiling, independent row limits,
reservation-before-ID admission, and immutable no-delete history remain unchanged.
No persisted configuration, profile digest, identity or existing capsule is
rewritten; existing targets retain exact custody. This bounded allowance provides
additional continuation headroom, not unbounded long-lived operation.

A **genuinely new command** with a new ID and current full-union Query authority
may validate and mount a **complete** historical state after its predecessor's
intent deadline or Write grant expires. Historical integrity validation must be
a distinct internal path, never an `ignore_expiry` switch on original-ID APIs:
validate contiguous complete custody, retained original admission bodies, exact
configuration/guest/profile/parent/final snapshot/trace pins and retained write
receipt digests. Current actor/audience/source ownership and the entire retained
dependency union must authorize before any private historical capsule or WAL is
read, and must be rechecked before successor admission and publication. Fenced
historical sources remain fenced. New writes require current exact Write grants
and the existing full-union Write check; historical receipt custody cannot grant
new effects. Historical data is not reclassified by a replacement grant.

This exception **never** resumes pending, begun, uncertain, malformed or expired
unfinished work; reexecutes a historical step; retries/materializes an expired
original ID; rebinds an old ID; republishes old candidates as a new query result;
or renews any deadline, receipt, Write grant or provider authority. A new command
must execute its own query and publish under its own original current pins.
Existing finite runner entry points keep their historical live-intent checks.
No private transport/provider guard may be removed on the strength of this
amendment or a Store-only test.

Implementation is staged on the hosted-runtime delivery card. The initial
`memory_capsule_*` Store APIs retain exact command/preparation bytes and provide
**original-live-intent local reads only**; they implement no session head,
historical-state mount, compiled execution, WorkRouter, remote receiver or provider
path. A metadata-only previously admitted ID cannot retrospectively acquire a
capsule. Read results have content-redacted Debug and no serialization contract;
returned bytes are not a disclosure lease. Historical recovery requires the
separate compiled runner integration and exact-head independent security review,
real compiled recovery/replay/race/quota/canary tests, required CI and normal
landing before private deployment. Live multi-turn/restart/app acceptance remains
required; this text is not qualification or cutover permission.

## Alternatives

- Enable database ABI or FTS SQL: rejected; neither admission nor closed typed
  catalog permits that shortcut.
- Rename overlap scoring FTS and add owner strings: rejected; neither full-text
  semantics nor current authority follows.
- Filter only during sync, or accept asserted owner/scope: rejected; stale grants,
  caches, prompts and other exports bypass disclosure control.
- Separate ownership database or new hub method: rejected; duplicates custody or
  changes frozen wire unnecessarily.
- SQLite inside Wasm: possible future choice, not selected; adds compiler/VFS
  qualification without being necessary for this bounded term-query profile.

## Consequences

This is a proposal, not implementation/privacy qualification. Scoped-path
implementation waits for independent review and merge. Pure synthetic native
replay regression development is independent; it does not enable private memory.
Immutable source ownership intentionally withholds transfers. Derived provenance
and receiver/export fencing are mandatory, not deferred behind an index unit
test. An unsupported private disclosure path stays closed.

## Verification

New obligations, not tests claimed to exist or pass:

- `memory_query_refuses_foreign_owner`, `memory_query_refuses_missing_scope`:
  actual runner/compiled guest, exact authorized positive and indistinguishable
  missing/foreign/absent/inaccessible refusals.
- `memory_query_rechecks_after_wait_and_restart`: independent Store connections,
  demonstrably Pending publication, revoke/expire, release, zero disclosure;
  restart and original-ID retry cannot resurrect authorization.
- `memory_query_rejects_stale_generation_and_derived_export`: stale source/corpus,
  foreign candidates, cache hits, provider prompts and mixed archives fail closed
  with an independently authorized control.
- `memory_write_journals_only_own_data`: compiled guest, abort rollback, foreign
  paths/IDs/provenance refused, immutable import and independent replay.
- `memory_write_requires_local_admin_and_preserves_provenance`: authenticated
  administrator positive; remote actor, cross-owner/scope, stale generation,
  revision conflict and revoke-during-write negatives; original-ID retry cannot
  relabel, renew or disclose a denied write.
- `memory_query_refuses_authorized_id_and_summary_laundering`: a synthetic guest
  reads one unauthorized dependency and selects an otherwise authorized ID or
  writes a local summary; the trusted full-union fence rejects both, including
  after deletion, code cut and reopen. An isolated authorized control succeeds.
- `brain_sync_never_pushes`: real sync and guest writes leave independently
  reopened upstream ref/object custody unchanged across restart/fault paths.
- `memory_fts_profile_is_bounded_and_replays`: exact AND/order semantics,
  version/work/size controls and every compiled-step filesystem hash.
- Existing M1b.2 obligations remain: `ten_shadow_turns_replay_identical_fs_hashes`,
  `shadow_duplicate_turn_after_restart_does_not_redispatch` and
  `secret_store_values_absent_from_retained_artifacts`, including real compiled
  execution/replay, TCP fakes, error/timeout/restart, all retained file/SQLite-WAL/
  trace/Git canary scans and zero chat/device acts.

Add synthetic golden runner/provenance fixtures without changing frozen wire
fixtures. Run unchanged applicable conformance with exact counts/skips. Library
proof is not authenticated receiver, installed deployment or live provider proof.

## Approval

Independent exact-head review, required hosted CI and normal merge queue landing
are prerequisites. Acceptance does not qualify the private route or waive any
original M1b.2 replay, secret, backup or deployment-artifact gate.

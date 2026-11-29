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

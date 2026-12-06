# Independently granted Work child custody

Status: implementation contract under independent review. Owner authorized the
scoped security boundary on 2026-12-06; that authorization is not qualification,
review approval, a grant, or permission to activate private serving.

This supplements ADR-0048 and ADR-0051 without changing the frozen router methods,
intent catalog, action/event envelopes, Wasm ABI, or original installation IDs.
ADR-0010's original turn/call/epoch and cancellation fences remain mandatory.

## Required invariant

A registered Work executor may orchestrate a finite child operation under a
separately authenticated, independently current child Witness. It cannot lend
its Witness to the child, replace an historical Session target, inherit a grant,
complete as the child, or use a trusted-local administrator memory write.
Exact equality between the selected gateway's nested origin.coglet and the
original Work executor remains mandatory. The old gateway and all original
Work, memory and fast-loop installation histories remain unchanged.

The immutable binding retains the complete original Work request, link and
executor Witness; child target and Witness; distinct original child command ID;
exact command digest, Query intent, actor session reservation, proposed actor
writes, imported metadata and full dependency additions. The original Work ID
and child command ID are distinct. A child command may belong to only one
parent. Admission must not adopt an existing/pending/uncertain command or renew
an old ID. Child actor and ticket must equal the parent actor and ticket: target
separation never grants authority to substitute an actor or discard a ticket.
Each target's own enrollment, signed delegation, operation grant and complete
actor Query/Write/dependency union are independently checked. Parent and child
must be in the same sole Store and attending hub; cross-host child commands are
not specified by this trusted-local composition contract.

The required final finite mapping is remember -> memory actor command, recall ->
memory query command, ask -> memory query and native fast-loop command. At most
two children may be admitted per Work request, one per role. This first custody
implementation admits only the memory role; native fast-loop remains unavailable
until its original-command/runtime/provider-result evidence contract is reviewed
and implemented. Memory's actor-session receipt is NOT a native provider receipt.
The embedding must bind the original kind/text to the actual reviewed command
planner before execution; a digest or role name is not a semantic validator.
Remember is not rewritten into ask. Metadata admission alone does not authorize
any runtime or provider invocation.

Every private history/capsule/WAL read, preparation, begin, actual guest step,
completion, provider poll and return publication must recheck the original parent
and independently current child plus full dependency union in the same owning
writer transaction. For a NEW command over completely finished historical epochs,
"original parent" means this new operation's parent: historical parents, deadlines
and Write grants remain immutable evidence, not perpetual permission leases.
Current new-parent authority plus the independently authenticated original child
must authorize the entire retained Query union before any historical read. A
pending, begun, aborted or uncertain old operation cannot enter this continuation.
Cancellation does not erase a completed historical effect or authorize its replay.
Preserve each target's own manifest, Session history and WAL
locks. Parent cancellation, expiry, link/config retirement, grant revocation or
clock rollback refuses further effects/disclosure. The parent receiving-runtime
logical deadline is immutable; child absolute Unix deadline and child-runtime
logical deadline are independently bounded before dispatch. A child cannot
reconstruct or extend the parent's logical clock from wall time.

Only a completed original child command with durable actor-session/runtime and
compiled WAL verification may supply a child receipt. A receipt joins immutable
parent binding and original child ID/target/session/final runtime pin, not a
caller-supplied success boolean or self-hashed JSON. Receipt persistence and final
current authorization share the sole Store writer. Metadata completion never
exports recalled text. ProviderDisclosure requires its own exact provider and
full union under current authority at every real socket poll. A child receipt
never grants provider access, private report return, or peering disclosure.

This custody layer passes NO private bytes between targets and has no result
getter, provider dispatch or success-completion API. Trusted-local fresh-child
execution now joins both Witnesses in the same writer for preparation, WAL
installation, unresolved begin and compiled step/full-WAL replay/completion. Its
unsafe Store callbacks are restricted to the reviewed embedding and are NOT
execution receipts. They now receive a same-writer current-authority check that
must run after blocking preparation and immediately before private observation,
actual guest execution and compiled replay. The compiled entry returns only `()`;
its typed remember planner emits exactly one write and NO query. Raw public
capsule/runtime/materialization/session entry
points conservatively reject child-owned targets, even with valid child grants.
Only combined transaction-local helpers may enter that custody. A local
remember/recall/ask continuation validates query-shaped OR exactly one-write
remember completed original Session history and full compiled WAL replay under
both NEW operation Witnesses. Remember appends exactly one fresh actor write,
with an empty query and zero limit; it never fabricates a query or repeats an old
write. Its proposed exact write metadata and new source binding are fixed before
history loading. The current exact-generation Write grant/full Write union and
full Query union (including proposed additions) are rechecked before private
history and at every supplied same-writer check. The derived plan must retain
those exact proposed writes. Historical Write grants remain integrity evidence,
not new effect permission. Read-only history loading, derivation and new actor
admission share ONE writer; there is no persisted planning-only credential or
check/admit gap. Existing WALs/code/seed are unchanged, and the next epoch uses a
fresh exclusive WAL. Aborted history, integrated provider composition and
installed routing remain unqualified. The compiled continuation returns only
`()` or its distinct no-result retained runtime owner below.

Original local completion now persists an immutable receipt in the SAME commit
as actor-session sequence 3, after compiled execution and complete WAL replay.
It binds the original parent/child/request/link/plan hash, command and preparation
hashes, original epoch/guest and final configuration/snapshot/trace. Receipt insert
or completion-audit failure leaves the already-committed unresolved begin; actual
WAL effects can exist and must not be retried or adopted. A missing receipt is
never synthesized from sequence 3, an audit row or a caller success claim.
`Store::work_child_memory_receipt` reconciles only the original fully committed
receipt under both independently current authorities, full Query/Write union,
independent clocks and exact latest head. It does not open or mutate the WAL,
execute, return private results or complete Work. Clock/authority metadata may
advance; "read-only reconciliation" is not a promise of zero SQLite writes.
The opaque `MemoryChildReceipt` is NOT proof of a currently retained native WAL
owner, a provider receipt or a publication lease. Its crate-private supplied-
transaction `receipt::authorize_in` must be joined with actual owned runtime and
provider/disclosure gates at every real poll/materialization. It opens no nested
writer and accepts no foreign callback/cached observation as authority. No
installed serving guard or parent-success guard is relaxed by this local seam.

The distinct `MemoryChildRuntime<K>` is a move-only owner of the actual original
completed RuntimeService and the embedding's continuously held protected-root
custody. Only the original run can create it, after full compiled WAL replay,
existing-only reopen and independent current-service trace observation in the
same completion writer. The service is private, has no execution/result accessor,
and drops before root custody. The runner's `*_retained` entries return this owner;
old `()` wrappers immediately retire it. Receipt lookup cannot reconstruct it.
Its crate-private `authorize_in` checks original receipt/parent/child/full union,
observes the actual held service and compares the complete original final pin,
then freshly checks both clocks/authorities AGAIN in the supplied transaction.
The local Store wrapper returns no bytes or reusable observation. This concrete
current-runtime component is NOT the provider/transport join or a publication
lease; the provider owner must retain it across every actual Pending wake and
compose its own disclosure, Work cancellation/retirement and syscall gates in
that SAME writer. No foreign observation callback is accepted by this core.

Parent and child logical epochs/deadlines remain independent. Both Witnesses
must use ONE trusted Unix observation at the sole Store/Authority receiver per
sample: its pre-existing global Unix high-water cannot accept separate wall-clock
observations interleaved in one transaction. This is an explicit typed clock API,
not a max/normalization of one runtime's wall time into another. No remote Unix
reading is an authority clock. The child's logical deadline is immutable in the
binding. Fixed-width uint64 high-water rows
in the same Store prohibit rollback across committed phases and reopen. A later
source-to-destination handoff must independently authorize the destination and
append the complete inherited source dependency union in its durable custody
BEFORE materializing readable bytes. Bind input/result provenance to both original
children and retain it in fast-loop state, pending model intents and receipts
across restart. Merely checking each target's preexisting union is insufficient.
Sibling-handoff/revocation and restart controls are mandatory before enabling it.

The no-byte provenance precursor `MemoryChildDisclosure<K>` now consumes and
retains the actual original `MemoryChildRuntime<K>` for an intended distinct
ask-only receiver. Its sole-Store immutable row retains the FULL original source
Observation (including its original target), the intended receiver/intent, and
separate receiver Query and ProviderDisclosure Observations. Source
ProviderDisclosure is independently required for that exact provider over its
full original union; the receiver independently authorizes its own full union
for BOTH Query and that provider. No source ID is retargeted, no grant is lent,
and no source or receiver provisioning is implicit. All original source rows,
WALs and identities remain unchanged. The source owner is observed and freshly
authorized around union checks; final union checks use the exact FULL clock
sample already validated after the original source's actual trace observation,
not a new Unix-only sample that discards logical deadline loss.

This precursor exposes NO result or readable input and admits NO native intent,
command, execution, provider call or receipt. It is not native receiving-clock
or fast-loop runtime evidence. It cannot reconstruct the source from retained
metadata; loss of the live owner still refuses. A future native input producer
must retain it and its OWN original command/runtime/clock custody, durably bind
readable input and model/result provenance, and invoke the supplied-transaction
core under the same writer for every materialization and actual Pending wake.
Until then public execution/disclosure/session paths refuse the destination,
and combined memory-child admission and continuation also reject that receiver
BEFORE private history. Administrative metadata-only source/grant/dependency/
record provisioning remains separate and exposes no private bytes; subsequent
union changes cannot renew this exact original custody. Direct parent success,
installed private ingress and provider activation remain disabled.

Only the original authenticated executor may issue the original intent.complete.
A succeeded result requires all children required by the original kind to have
matching successful receipts plus independently current return/disclosure gates.
Non-success completion instead uses durable denial/cancellation/uncertainty
custody; it must never fabricate success, repeat a child effect, or claim rollback.
Late child receipts after a parent terminal are audit-only. A direct legacy
completion must not bypass an admitted child obligation. Terminal retries may
reconcile the identical original receipt only; uncertain children cannot be
redispatched, replaced, adopted, or mapped to fresh IDs. Cancellation does not
undo a completed effect. Loss of live move-only attempt custody fails closed;
original-ID read-only reconciliation needs complete retained evidence.

## Suggested mechanism

Use additive immutable tables in the existing Store, keyed by executor Work ID
and finite child role, with unique (child target, command ID), no eviction and
bounds inherited from Work's permanent 4096-item capacity. Reserve row/body
capacity before permanent admission. Bind actor-session admission and child
custody in one IMMEDIATE transaction. Use move-only attempt/execution objects,
not serializable capabilities. Reuse actor_session admission, transition and
completed-original checks without modifying their target equalities.

Preserve existing same-target Work-memory identity and grant contracts; its
legacy admission/history/consume/run/completion gates reject child-owned targets,
including paths that call transaction-local actor-session helpers directly.
Refuse legacy actor entry for a command owned by child custody. Do not connect
public Work to private
Unix services. Use existing TargetPin/coordinator reuse only as runtime ownership,
never as grant proof. Reuse the transport owner's per-poll publication fences and
original-operation drain registry rather than creating a second authority store.

## Qualification obligations

Contract/source review is independent of the owner authorization. Required
positive/negative controls include two real independently enrolled targets,
exact actor/ticket equality, wrong parent/request/child/command/role, missing and
revoked child grants, parent revoke/cancel/deadline/clock loss, duplicate admission
through a second connection, rollback on suppressed custody/audit insert, bounded
capacity, immutable replacement/rowid attacks, uncertain attempt loss, exact
completed receipt reconciliation and direct-completion bypass. Compiled native
consumers, original Session/WAL preservation, actual provider/transport clocks,
mutants, required CI, merge queue, idle hosted rollout and live nested-origin
comparison remain separate mandatory gates. No metadata test qualifies them.

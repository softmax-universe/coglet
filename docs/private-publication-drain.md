# Local publication drain interlock (not installed private qualification)

Private ingress, private Work links and unqualified provider paths remain refused.
The API in `coglet-proto::authority::publication` is an internal trusted-local
mechanism, not a new peering method, delegation, remote acknowledgment or grant.
Installed NONPRIVATE `peer.accepted` replies and local origin `intent.report`
socket writers now register through it; private ingress, provider results and
other private return paths remain unqualified.

## Receiver dequeue/application custody (still NONPRIVATE)

Installed Work ingestion now holds the existing sole-Store IMMEDIATE writer
through exact inbox-head selection, capacity, peering authorization/dequeue,
Work custody and audit COMMIT. An independent revoke cannot commit between
that dequeue and application. Storage/audit failure rolls back BOTH domains;
retry reads the original inbox row and bytes. Suppressed inbox deletion is a
durability refusal, never successful Work admission. This is local receiving
custody, not a remote application-drain acknowledgment or execution lease.
Assignment and each actual Adapter write retain their independent current
Witness, route, clocks and original-payload checks.

Normal ingestion no longer needs a separately committed staged copy. Historical
staged rows and original permanent receipts are preserved. Ordinary
`work_router_recover` only reconciles outbound uncertainty; it never grants old
inbound rows authority. The opt-in `work_router_recover_authorized` additionally
requires the complete ORIGINAL nonprivate peer.route envelope, authenticates its
canonical digest/actor/ticket/target against the receiver's permanent receipt,
then rechecks the exact staged route/payload and current peering authority in
the same writer as application. Unrelated staged inputs remain inert. Missing
original bytes cannot be guessed; private envelopes always refuse. Today's
public classification cannot prove a historical envelope was nonprivate.
This library seam is not installed private recovery or provider qualification.

## Required invariant

A successful revocation/configuration receipt must not precede retirement of every
actual affected transport owner. Original identities, source-owner-epoch, actor,
correlation, payload/digest, operation and immutable custody remain unchanged.
Current authority and receiving-runtime clocks must be checked at final
materialization and every actual write, including each Pending wake. No SQL,
State or Authority lock may cross network waiting. Timeout, owner death, missing
notifications or a lost caller do not prove retirement. A local reset cannot
retract bytes already consumed by a remote application; current receiver
admission/dequeue/execution checks remain independent requirements.

## Suggested mechanism implemented here

The existing Authority database retains publication invocation IDs, a process
owner-incarnation nonce, an original-custody digest, active/retired state, and
original-operation drain IDs/input digests. No request/reply body is recorded.
The caller retains the full immutable original tuple and checks it afresh; the
digest is a binding, never an authorization capability.

One pending drain closes ALL new publication registrations in that database.
This conservative domain-wide denial avoids assuming a complete dependency index.
Fresh registration and each actual write use one IMMEDIATE writer transaction;
its authorizer must sample actual current provider/receiver authority and clocks,
not a cached Value, name match, socket health or the one-use mapping diagnostic.

Row triggers prevent INSERT/UPDATE/DELETE of the five proto authority tables
(peers, grants, scopes, ended tickets and delegations) while any registration is
active. They also cover replacement provisioning and independent `_in` callers.
Mutators currently return their normal storage failure when that interlock fires;
this is NOT a successful revoke and MUST NOT be converted to an applied receipt.
Unrelated operations may also refuse: availability is deliberately conservative.
The triggers do not turn a read-only `authorize` into a lease or add authority.

A mutation owner must:

1. Authenticate its original trusted-local operation and retain its exact input
   digest/receipt custody. Stage `begin_publication_drain_in` in its original
   admission transaction (or use the standalone local staging API), COMMIT,
   and release every SQL/State/Authority/boundary lock.
2. Supervise the actual registered transports. Their durable cancellation checks
   run on bounded blocking workers with an absolute freshness deadline covering
   capacity/worker queueing; periodic observation only initiates cancellation.
   It is NOT the synchronous drain-completion criterion.
3. Wait, within the ORIGINAL operation deadline, until the actual transports
   reset/stop (or normally FIN-ACK) and release their last registration. Queued
   blocking-worker output retains its registration. Extra clones delay drain.
   Last-drop retirement persists off-reactor on bounded blocking capacity. If
   retirement persistence/capacity fails, the durable active row remains.
4. Reauthenticate, read the retained original receipt (a completed retry must
   never reapply the mutation), acquire an IMMEDIATE transaction, recheck drain
   readiness, perform the exact mutation, complete the matching drain, and commit
   the original receipt/audit in that SAME transaction. Final receipt/audit failure
   rolls back completion and keeps admission closed. Never publish `applied`
   before this commit. Other pending drains independently keep registration off.

Operation identity/digest retries are exact. Completed drain rows and retired
publication identity rows are retained; DELETE/REPLACE and resurrection are
refused. Registration bounds BOTH active invocations (128) and total permanent
publication rows (4,096), under the same writer. Sequential completed acceptance
retries therefore cannot grow this registry without limit. Exhaustion refuses
new registration without eviction, identity reuse or unguarded reply fallback;
retained original admission receipts remain independent. An active-state index
bounds normal active scans within that finite registry. No automatic compaction
or capacity reset is authorized. No sweeper, PID/heartbeat expiry or automatic unfencing is provided.
After an unrecoverable owner crash, outstanding custody deliberately leaves the
domain unavailable pending separately reviewed recovery, rather than claiming a
reset acknowledgment. Publication registration by itself never authorizes an
ordinary/unguarded send fallback.

## Production local configuration integration (not private ingress)

The installed trusted-local operator Service now stages its configuration drain
in the SAME IMMEDIATE transaction as original operation admission and its audit.
The internal drain key is domain-separated over OS UID and original operation ID;
its full input digest additionally binds the pinned provisioning actor and canonical
timeout-independent request. These opaque local keys do not change the original
operation ID, UID, actor, request, wire capability or receipt. A different actor or
intent cannot take over an outstanding drain. Existing terminal retries read the
original receipt without reapplying configuration or reopening a completed drain.

If any actual registration is outstanding, the Service returns the original
committed `queued` observation, not `applied` and not a synthesized failure. It
never waits under State, boundary, Authority or SQLite locks. Actual transport
cancellation/retirement remains independently owned. As with existing queued
configuration storage failures, the caller retries the SAME original operation;
this bounded integration does not add a background configuration executor or
promise completion merely because a socket wait timeout elapsed. Losing a socket
waiter or restarting the Service does not clear the durable denial.

After actual retirement, a same-ID attempt reauthenticates current protected
provisioning, checks drain readiness, and commits the exact configuration effect,
drain completion, original receipt and audit together. Definitive semantic failure
likewise completes the drain ONLY in the same failed-receipt/audit transaction;
storage/audit failure keeps the original queued receipt and denial. Enrollment
window/invite liveness remains staged until the effect transaction commits.

This joins the normal operator grant/memory configuration route, not all direct
Kernel/Store setters. Component tests use the production AF_UNIX server, Kernel,
Service, OS peer credentials and independent same-file Authority connections.
An additional real encrypted PeeringSession publisher test joins that socket
operation to actual flow-control Pending/reset(1) or normal FIN-ACK retirement.
Its handler/policy are synthetic and its route is nonprivate; it does NOT qualify
installed private ingress, a provider, cross-host receiver processing or product
consumer authority. No production private guard changes here.

## Installed nonprivate acceptance reply integration

The installed peering Service overrides `handle_route_reply`: an admitted public
request's exact immutable tuple/digest is registered in the same sole Authority
DB. The final accepted frame is paired directly with that invocation's actual
transport owner. Registration and each actual write/FIN poll check the original
permanent admission receipt, current link/route/origin, local kill generation,
four authority layers and retained nonprivate classification in one IMMEDIATE
writer. The receiver-process logical clock is sampled after those checks; no
saved clock lease or diagnostic mapping is recovered. Registration work runs
off-reactor with bounded capacity retained by its actual blocking owner.

Installed registration uses `register_publication_pending_transport`: before
handoff, dropping a handler or a completed/queued blocking-worker output leaves
the durable obligation ACTIVE. That object does not own its separately held
responder stream's reset ordering and must not claim retirement. Only after the
actual responder StreamGuard holds the registration does it notify transport
attachment. That owner resets/stops before dropping the registration on validation
failure, or transfers both into the publisher for reset or normal FIN-ACK custody.
Abandoning an unattached result deliberately leaves a durable unavailable domain,
even if the separate stream later resets; no inferred acknowledgment or sweeper
repairs it. This is conservative availability loss, not reset proof.

A registration failure after durable admission returns only bounded retryable
unavailable, never an unguarded accepted fallback; the caller may retry identical
original bytes. Common pre-admission errors and private refusals remain bounded
ordinary error frames, not private result materialization. No payload is retained
by the publication authorizer: it keeps only the original digest and scope pins.

The audited direct peering setters now refuse with `unavailable` while ANY
opted-in publication is active. The check acquires the existing SQLite writer
before reading current registration state, and keeps that writer through the
exact effect/audit COMMIT. It covers link pin/revoke, route pin, origin pin/revoke,
four-layer grants, classification, actor-owner binding, and local kill/reset.
No effect or success audit commits on refusal, including a kill refusal. A caller
MUST NOT interpret `unavailable` as a successful latch or revoke. This conservative
availability restriction also applies to unrelated and unchanged provisioning.

These setters are NOT drain executors: they never stage a synthetic operation ID,
wait under a lock, or promise cancellation merely by returning a refusal. Their
original authenticated operation owner must stage denial, release locks, and
supervise actual reset/FIN-ACK and last-owner retirement before retrying. A
blocked/abandoned owner or failed retirement persistence retains the obligation.
The already-installed local configuration route supplies its original-operation
join; a direct setter caller without one remains unavailable rather than falsely
reporting success. The actual peer acceptance test verifies setter refusal while
the installed Service reply is owned, staged deny, real code-1 reset (including
a partial-frame case), durable last-owner retirement, THEN setter success.

A current standalone Store initializes publication/drain custody atomically with
its schema, even before Authority is opened; this creates no peers or grants.
An older pristine Store may provision before Authority initializes its registry.
An incomplete Authority schema is NOT that pristine case and fails closed.
Existing Store handles opened before Authority initialization re-read the
registry under the writer; no cached startup `no publications` verdict is used.
This is an explicit check in the ten audited setter methods, NOT a database-wide
trigger on arbitrary raw SQL. Admission, permanent receipts, inbox dequeue,
audit append, publication cancellation and retirement are not blanket-frozen.
Labelled disposable corruption tests independently exercise per-write authority
and original-receipt defenses; those raw SQL writes are not production mutations.
Future writer entry points must join the same invariant before use.

None of this is remote application-drain acknowledgment. Actual provider
authority, receiving consumer clocks, final Work result joins and all private
paths remain unqualified and disabled. These implementation checks do not
authorize activation or a hosted rollout of this bounded subset.

## Memory source/grant and abort invalidation

Required invariant: a successful source fence, grant replacement/revoke or runtime
abort must not precede actual affected publication-owner retirement. A refusal is
NOT a successful revoke, abort, remote cancellation or receipt acknowledgment.

Suggested mechanism here: additive INSERT/UPDATE/DELETE triggers on
`scoped_memory_sources`, `scoped_memory_fences`, `scoped_memory_grants` and
`scoped_memory_aborted_v1` conservatively refuse while ANY publication in the
same Store is active. Direct Store calls propagate their normal storage failure
and roll back their transaction, including clock/history/audit changes. Supplied
transaction callers must propagate the failure too: SQLite ABORT rolls back the
statement, not earlier statements in a caller's transaction. REPLACE (including
implicit rowid collisions), UPSERT and independent connections cannot bypass the
row gate. Existing immutability and authority checks are not weakened.

The shared publication custody initializer runs inside the Store schema writer,
so Store-first and Authority-first startup install the same registry without a
nested transaction, a second database, or synthesizing authority. Reopening an
older memory schema adds gates without rewriting original rows or retiring owners.
Normal successful runtime custody and monotone dependency extension are not
blanket-frozen. They do not acknowledge cancellation; actual current-union checks
at each private poll/materialization remain separately required and unqualified.

The existing operator memory configuration path already stages its original
UID/actor/intent drain and joins effect/receipt/audit/completion. Direct source
fence and Session abort APIs do not gain an invented operation ID or drain
executor: their authenticated owner must first supervise its original deny/drain.
An unfinished owner leaves them unavailable; no process-exclusion rule is added.

Controls cover direct independent Store writers and raw SQL aliases; actual
registered NONPRIVATE executor Adapter/Unix fd controls pair memory configuration
with original OS-credential operator receipt, no-first-byte denial, terminal
completion distinct from transport retirement, observed EOF, extra-owner hold,
final audit rollback and exact retry. Their synthetic memory grant is NOT an
authenticated dependency of that Work item. They establish local invalidator
ordering, not compiled private memory, provider authority, supervised nested
clocks, receiver processing, or private ask/remember/recall qualification.

## Separate Kernel action-ticket invalidation

`Kernel::end_ticket` also uses the same conservative retirement check, under
its original Store's IMMEDIATE writer and before ANY ticket tombstone, delivery
cancellation, audit or in-memory DispatchFence update. This is the Kernel action
`ended_tickets` domain, not the separately guarded `proto_ended_tickets` table.
With any opted-in publication active it returns `Unavailable` and does not end
that ticket. The rule is deliberately database-wide, even if that public
acceptance route does not derive authority from this action ticket.

The API does not gain an invented operation ID, remote ACK or background drain
executor. An authenticated owner must separately stage its original-operation
denial, release locks and supervise the actual last transport-owner retirement
before retrying the unchanged actor/ticket. Missing/incomplete Authority registry
fails closed rather than treating it as zero owners. Normal cancellation and
audit rollback semantics remain atomic after retirement. Actual installed
NONPRIVATE Service tests exercise refusal before first write and after receiving
a real partial-frame header, staged denial, actual code-1 reset and durable
retirement, THEN successful ticket mutation. Component controls separately check
no delivery/audit/live-fence effect on refusal, extra-owner retention, corruption
and durable cancellation after reopen. Neither is private/provider qualification.

## Installed NONPRIVATE origin-report socket custody

The installed `Adapter::deliver_one` origin branch now registers the exact
original report tuple (surface/epoch, Witness pin, request, original correlation
and payload digest) before entering its real Unix write path. It retains the
actual `DurablePublication` in the `Link` that owns that fd. Pending registration
cannot claim retirement until that concrete owner acknowledges attachment.
Registration and each actual report syscall use the same transaction-local
current Work/adapter/Witness/peering/clock checks as the existing delivery gate,
in the SAME Authority IMMEDIATE writer. There is no nested independent Store
writer, cached authority boolean, unguarded report fallback or new receipt ID.
The ordinary executor-assignment branch still uses its previous per-write gate;
it is NOT registered by this origin-report change.

AF_UNIX full-frame send is not a receiver/application acknowledgment. Every
report obligation therefore stays with the one-shot connection even after its
whole frame has been sent. The Link shuts down BOTH directions and destroys its
actual UnixStream field BEFORE dropping its registrations. The field order is
intentional, including shutdown-error/unwind cases. Extra registration owners,
failed retirement persistence or an unattached result retain the durable deny.
Queued blocking results cannot detach the fd from those obligations: the Link
owns both, and `Adapter::run` consumes it. `Running::drop` remains a stop request,
not proof of retirement; only actual fd closure and last-owner persistence count.

The installed loop checks the retained publications between bounded socket
receives; report writes reauthorize on every WouldBlock/Interrupted wake. An
original-operation drain can therefore return queued while the connection is
still owned, but never successfully apply an affected mutation before actual
close/last-owner retirement. Detection latency is not a successful-revoke fence.
No Store/Authority writer is held over socket readiness waiting. Existing absolute
frame budgets still include SQL queueing. A missing wake ends at that same budget,
not a renewed deadline.

Retained connection custody is bounded to 128 report registrations and 4 MiB of
encoded frames, with the shared registry's 4,096 permanent-row limit retained.
Capacity exhaustion refuses and ends the one-shot adapter, not eviction, identity
reuse or an ordinary-send fallback. These are encoded-byte and row bounds, not
an exact resident-memory claim. Direct Work-link pin/revoke and adapter-epoch pin
now use the same conservative retirement refusal under their original writer,
before effect/audit; even unchanged provisioning can refuse while a publication
is active. They are not drain executors or successful cancellation receipts.
Cancellation, receipt, sequence and inbox progress tables are not blanket frozen.

This joins an actual installed LOCAL NONPRIVATE return writer. It does not prove
remote/application drain, private final materialization, actual provider currency,
compiled child-consumer clocks, private assignment or whole Work dispatch custody.
All private/provider gates stay OFF. Tests with synthetic WAT or a test-driven
Adapter loop must retain those labels; neither grants live rollout authority.

## Installed nonprivate executor assignment connection custody

`intent.assign` now retains the same actual Unix connection owner, with a
separate assignment-purpose digest of the original pin/request/correlation/body.
Registration and every assignment syscall retain the strict assigned-state,
exact-body, current Witness/peering and sampled-clock predicate. A one-way trusted
local phase changes only after the complete encoded frame and final writer
commit succeed; partial bytes, WouldBlock, attachment or materialization cannot
advance it. No per-event receiver acknowledgment or new wire capability exists.

After full transmission, connection-owner checks still require the original
immutable request digest, current epoch/Witness/link/peering authority, nonprivate
nonbrowser classification, cancellation and original deadline fences. Normal
`assigned` to `terminal` to `returned` work progression is allowed: completion
scrubs the original body, but is not proof the fd or queued receiver bytes have
retired. A retained body, when present, must still match exactly. This owner-only
predicate is not exposed by assignment materialization or its write API and
cannot authorize terminal assignment retransmission. It preserves completion
accept/outcome while the live owner continues to block successful invalidators.

The actual stream closes before registrations drop; extra owners and failed
retirement persistence still retain their obligations. Assignment and origin
report registrations share the existing per-connection encoded-byte/row bounds.
This is nonprivate transport custody, not receiving application drain, execution
revocation, private assignment, provider currency or consumer composition.

## Late Work cancellation and retained connection owners

A terminal/returned Work item can still own its original assignment or report
connection. Exact-tuple cancellation therefore retains the cancellation fence
even after terminalization, for ordinary work as well as browser work. It never
replaces original terminal bytes/digest, restores a scrubbed body, changes the
Work state, or claims an external effect was undone. Report registration pins
its cancellation state under the same writer and rejects a subsequent transition
independently of payload equality, including originally `cancelled` reports.
Initial delivery of a legitimate cancellation report is still allowed. Existing per-poll/idle
publication checks deny that retained connection; actual fd destruction still
precedes registration retirement, and additional owners still delay a pending
operator mutation. Cancellation admission is NOT successful transport drain or
remote application acknowledgment.

Both origin cancellation and receiving executor cancellation require exactly one
affected cancellation UPDATE in their original sole-Store writer. Suppressed
updates and cancellation-audit failures roll back; receiving failure retains the
original inbox bytes for same-ID retry. Already-fenced retries preserve original
terminal evidence. Foreign tuples still refuse before mutation.

Local actual Adapter/AF_UNIX controls cover successful terminal assignment plus
completion accept/outcome, terminal origin report, exact late cancellation,
suppressed receiving UPDATE and retry, origin audit rollback, silent actual EOF,
and an additional registration owner delaying the real operator revoke. These
are synthetic NONPRIVATE Work fixtures, not compiled private consumer, provider,
remote cancellation, or hosted product qualification.

## Unqualified integrations

The mechanism presently guards ONLY opted-in registrations, the five named
proto authority tables, the ten audited peering setter methods, Kernel's
separate action-ticket mutator, the three audited Work/adapter setters, and the
four named memory invalidator tables. It is not automatic integration of every
invalidator: direct memory source/abort callers still require their authenticated
original-operation deny/drain join, as do other runtime durable ownership
controls and private Work-link retirement. Direct peering setters now refuse while live, but their callers still
need original-operation drain execution rather than assuming refusal cancelled
anything. All installed
private/provider gates therefore remain OFF. No cross-host ACK or remote
revocation authority was added. Sibling exact-origin/child-operation composition
must supply independently authenticated parent/child grants, provider checks and
receipt/deadline/cancel custody without bypassing Witness/target equality.

Local two-connection/storage/transport tests prove only this interlock's ordering
and conservative refusal. They do not qualify installed private ingress, remote
receiver admission, real provider authority, compiled consumer clocks, native/Mac
product behavior or the hosted ask/remember/recall chain. All of those, independent
final review, required CI, queue, rollout and live readback remain required before
private enablement or task completion.

# Local publication drain interlock (not installed private qualification)

Private ingress, private Work links and unqualified provider paths remain refused.
The API in `coglet-proto::authority::publication` is an internal trusted-local
mechanism, not a new peering method, delegation, remote acknowledgment or grant.
Only installed NONPRIVATE `peer.accepted` replies currently register through it;
private ingress, provider results and other return paths remain unqualified.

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

A pristine standalone Store may provision before the first Authority initializes
its registry. An incomplete Authority schema is NOT that pristine case and fails
closed. Existing Store handles opened before Authority initialization re-read the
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

## Unqualified integrations

The mechanism presently guards ONLY opted-in registrations, the five named
proto authority tables, and the ten audited peering setter methods. It is not
automatic integration of every invalidator: Kernel's separate `ended_tickets`,
memory source and grants, runtime durable ownership controls, and private
Work-link retirement still need their own joined admission/operation/receipt
fences. Direct peering setters now refuse while live, but their callers still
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

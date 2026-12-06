# Local publication drain interlock (not installed private qualification)

Private ingress, private Work links and unqualified provider paths remain refused.
The API in `coglet-proto::authority::publication` is an internal trusted-local
mechanism, not a new peering method, delegation, remote acknowledgment or grant.
No installed Service currently registers through it.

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
refused. No sweeper, PID/heartbeat expiry or automatic unfencing is provided.
After an unrecoverable owner crash, outstanding custody deliberately leaves the
domain unavailable pending separately reviewed recovery, rather than claiming a
reset acknowledgment. Publication registration by itself never authorizes an
ordinary/unguarded send fallback.

## Unqualified integrations

The mechanism presently guards ONLY opted-in registrations and the five named
proto authority tables. It is not automatic integration of every invalidator:
Kernel's separate `ended_tickets`, peering/link/actor-owner changes, memory source
and grants, runtime durable ownership controls, and private Work-link retirement
still need their own joined admission/operation/receipt fences. All installed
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

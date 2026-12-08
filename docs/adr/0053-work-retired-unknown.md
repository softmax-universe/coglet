# ADR-0053: Original Work administrative retirement with unknown execution evidence

Status: Proposed (operator-authorized direction; implementation and independent review required)

## Context

Executor assignment commits before the installed adapter sends `intent.assign`.
Losing that delivery does not produce a native operation ID, a completion, or a
remote report acceptance. The ordinary startup guard correctly refuses a fresh
peering epoch while that assignment remains unsettled. Neither absence of an
operation in the retained WAL nor expiration of a transport deadline establishes
that the original work succeeded, failed, or was accepted remotely.

## Required invariant

Preserve the original request, complete seven-field tuple, request digest, link,
Witness, both original deadlines, native identity, WAL and receipts. An explicit
administrative disposition must never fabricate execution evidence or change
remote settlement. Native effects must not be repeated. Existing current
Authority, publication, clock and epoch guards remain mandatory; unrelated
pending work still blocks startup. No SQL/WAL repair command is an admissible
implementation of this contract.

## Decision

Introduce a local, immutable administrative disposition `retired_unknown`, separate
from execution evidence `unknown` and remote settlement `not_established`.
It is not an `intent.complete`, terminal result, report, report acceptance,
request cancellation, deadline expiration, or authorization to retry. The original
Work row and its body, attempted flag, state, deadlines and messages remain
unchanged. Administrative custody is a separate append-only Store relation.
Neither router's retirement settles the other router's custody.

The trusted-local operator must authorize the exact retained executor assignment
under current authority, including the original consumer Witness and original
link. A new administrative operator check is additional to, not a replacement
for, that check. Revoked or mismatched original authority fails closed. The
original execution deadline is retained as identity/evidence, not renewed or
reinterpreted as the deadline of an administrative operation. Administrative
retirement never grants original execution after its deadline.

An admissible retirement first establishes a durable native no-reexecution
barrier in the original executor WAL, under its existing exclusive owner and
fsynced frame protocol. Only an opaque runtime-produced proof of that exact
barrier may commit the matching immutable Store disposition. JSON, a digest,
missing history, a pathname, a success flag, and a Store row alone are not proof.
The proof must retain native custody through the Store commit. The binding
includes the full original request and digest, complete link and digest,
Witness digest, both deadlines, executor target and original native install/WAL
identity. Missing original operation IDs remain missing, never inferred from
Work request/call/correlation IDs.

Restart must positively verify the exact original WAL barrier against every
retirement on which startup relies. It may then reserve a genuinely new epoch;
it may not reuse an old epoch, remap old pending work, or infer remote settlement.
The configured Work listener must still negotiate normally. A failure to verify
a barrier or any unrelated unretired pending row preserves the startup refusal.

Late original execution evidence may be retained as additional audit evidence,
without reopening assignment, publication, speech, automatic retry or settlement.
Original report/complete/expiry/recovery paths must not convert administrative
retirement into a fabricated terminal. Retired IDs remain permanently consumed.

## Suggested initial mechanism: unentered-runtime profile

A general per-Work barrier requires authenticated association through generic
guest state and every native effect. The initial recovery implementation should
instead be explicitly restricted to an original runtime with no committed guest
records, step zero, no unresolved attempt, no staged boundary, no queued inputs,
no pending actions/dispatches, no completed segments, no receiver operations and
no non-code guest files. It must refuse a runtime that does not satisfy this
predicate; it must not clear anything to obtain it. The evidence remains unknown
globally: this predicate does not assert that an unretained external effect never
occurred.

Under that admission predicate there is no retained original guest computation
or output to redispatch. Persist an exact original-request ingress tombstone in
the same native WAL. Refuse the original assignment before all ordinary and
surface event queues, before hub-inbox materialization, and at final ordinary,
database and detached guest-entry validation (including staged inbox contents).
Refuse original completion publication as well. Same ID with a changed payload
is a conflict/refusal, never fresh work. Other independently authorized request
IDs remain usable; a target-wide stop, disabled Work adapter, or permanently
paused guest is not a substitute for this barrier.

The operator opens the actual managed runtime using its existing trusted pins;
an unvalidated raw state projection may not write the barrier. Normal service
reopen validates retained barriers before scheduling/listeners. All target and
Store accesses follow existing SQL-before-native lock ordering. A verifier must
retain the original WAL lock or live runtime custody while producing an opaque
proof. A production deployment must keep the barrier-aware runtime installed;
rollback to a binary that ignores these durable fields is not supported.

This profile is deliberately narrower than general recovery. A runtime with an
attempt or retained effect requires its authentic original-operation recovery or
a separately reviewed stronger no-reexecution mechanism. Do not broaden the
profile merely to make a live recovery succeed.

## Crash and concurrency behavior

1. Native barrier failure or ambiguous append: no Store retirement; original
   native poison/unresolved rules remain. Never repair an empty/torn original
   WAL as part of retirement.
2. Native barrier committed, Store commit absent: native barrier remains sticky;
   exact idempotent retry can finish the Store disposition.
3. Store disposition committed: startup requires matching native proof. Missing,
   foreign, corrupt or differently bound WAL fails closed.
4. Concurrent assignment/complete/revoke: existing Store writer plus current
   Authority checks decide the winner. Native entry and retirement share original
   coordinator/WAL custody; an executing detached worker prevents retirement.
5. Repeating an exact disposition is idempotent. Changing its binding refuses.
   No delete, clear, reset or rearm operation exists.

## Qualification required before enabling recovery

Named tests must cover exact binding and current-authority success/refusal;
revoked/foreign/mismatched Witness, target, link and deadlines; unchanged original
rows and receipt history; nonempty/attempted/native-active refusal; WAL torn,
corrupt, symlink and competing-owner refusal; append/Store crash boundaries and
idempotent reopen; both event and embedded inbox ingress; retained/queued and
detached guest-entry paths; original completion/report/expiry suppression;
unrelated requests still executing; unrelated pending rows still preventing
startup; actual stopped-daemon recovery followed by configured Work negotiation
and stable canonical services. Existing ordinary startup and epoch-reuse negative
controls must remain. Source/unit success alone does not qualify a live recovery.

## Trusted-local operator and live verifier profile

The initial operator entry is `coglet-hub retire-work STATE_DIR RECOVERY.json`.
The private recovery object contains only `router_config` (canonical router JSON),
`request`, `operator` (complete current `WitnessPin` for `manage.write`) and `reason`.
It takes the ordinary hub StateLock and authenticated offline DeviceHandler;
there is no network/guest RPC or arbitrary Store editing facility. The initial
profile refuses plural adapters and any durable memory attempt/delivery or
accepted `intent.complete` evidence. Current original consumer and additional
operator authority are checked under the same Store writer, twice around the
native barrier. Original execution deadlines are never resampled.

For startup, the runtime router config may opt into
`work_barrier: {"socket":"/canonical/private/barrier.sock","uid":N,"target":"coglet:..."}`.
The hub peering `drive` config pins
`work_barrier: {"socket":"/canonical/private/barrier.sock","uid":N}`.
The canonical socket parent must be owned mode 0700 and the socket mode 0600.
Kernel peer credentials and this trusted-local UID provisioning authenticate
both ends; mutually hostile processes sharing that UID are outside this boundary.
The verifier checks authenticated managed-code history and exact effective grants,
then verifies the complete immutable binding in the actual live original WAL.
A fresh challenge and bounded five-second session retain the native coordinator
through the Store epoch commit and finish handshake. Lost custody refuses startup;
a committed epoch remains consumed. The first profile supports one retirement.
Runtime recovery exposes the verifier before dialing the hub. Supervisors must
start runtime and hub in that order within their ordinary connection budget;
a fully sequential hub-first start is not a supported recovery sequence.

Retired tombstones still count toward total retained-row bounds, not live-work
capacity. Ordinary idle expiry selection excludes them before taking a writer.
No configuration entry disables Work, peering fences or normal epoch rotation.
After reviewed merge, stop canonical writers, preserve original evidence and
configuration, deploy both barrier-aware binaries, use the supported operator,
then qualify the real configured Work listener and stable services. A successful
administrative JSON response alone is never live acceptance.

## Consequences

Recovery can restore local service without lying about execution or remote
acceptance, but it does not fulfill the retired request. No automatic resend or
compensating effect is permitted. Exact original evidence and the administrative
reason remain available for audit. Until the complete implementation is reviewed,
green, merged and deployed, this ADR authorizes no production state mutation.

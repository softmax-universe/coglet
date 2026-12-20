# Trusted-local retained-LKG code restore

`Kernel::check_promotion_probation_and_restore` composes an ordinary probation
check with retained-LKG restore when that check returns `RollbackRequired`.
`restore_retained_lkg` resumes an already contained operation after restart.
These are optimizer-owned, trusted **in-process** embedding APIs, not new wire
methods or a production startup switch. The Router still owns realtime routing;
the optimizer crate acquires no dependency on the hub. ADR-0019, policy DRAFT
status and the policy-v0 qualification gates are unchanged.

## Custody and authority

The existing hub Store is the only registry. Immutable restore intent and signed
outbox tables retain the failed operation, historical stable applied provenance,
complete stable files, observed current code basis, current policy, caller scope
and authorization revision. The selected destination comes only from the retained
stable pointer intersected with its original proposal, signed patch, dispatch
attempt, applied receipt and stable health history. No rollback commit is accepted
from the caller. Historical gate reports are not repurposed as current promotion
eligibility, and no proposed/activating promotion receipt is fabricated.

Before reading a new producer basis, unresolved original promotion attempts are
reconciled through `hub.receipt` using their exact original actor/ticket/operation.
Queued or unknown results refuse a new restore. The in-process DeviceHandler basis
also refuses pending code. Restore allocation uses the existing router signing
watermark, taking one above both that allocator and the receiver's witnessed
floor. A committed signing claim is one-shot: signer failure or process death
leaves a gap and cannot authorize another signing attempt. A committed claim
without retained signed bytes is terminally abandoned for this failed operation:
reopen returns a fenced refusal, not a second signature. This intentionally
chooses the acknowledged stop fallback rather than automatic signing retries.

The explicitly provisioned `PromotionBoundary` signer may read
`Store::restore_signing_snapshot(target, generation)` to obtain both exact full
maps. It must produce a signed filesystem patch whose result is precisely the
retained stable full map, including deletions. Signature, base CAS, full resulting
files and executable digest are independently checked before committing the exact
signed bytes. No transport poll occurs before that commit. The existing dispatch
worker then claims one attempt. Subsequent calls only reconcile its original
receipt; they never resend the patch after an ambiguous attempt.

New-effect restore eligibility is checked before signing retention and every
patch transport poll: current registration, grants, delegation, unended caller
ticket, fresh rollback authorization, pinned authority revision, current
policy/repository, authenticated build, compatibility and executable policy.
Original receipt lookup (including cached replies) still requires fresh current
registration, receipt grants, delegation, ticket and rollback authority plus exact
original signed-byte/attempt matching. It validates immutable historical stable
custody, not the mutable latest-LKG pointer, current build eligibility or the old
lifecycle. Thus a late original receipt survives supersession without authorizing
another effect; completion alone performs the matching-generation lifecycle CAS. Compatibility must explicitly reject code that cannot safely
run against current private state. **Code restore does not undo data or external
world effects.** There is no permissive authority implementation.

## Precise receiver CAS scope

`InstalledPatchBasis` observes the live installed code at a serialized no-pending
receiver boundary. The existing installed receiver compares a patch's `base`
against that live code tree and uses the witnessed generation floor. This is the
installed CAS used here. `PatchStore::staged()` is a **preinstall** row and can
remain different from live installed code; it is not an independent authoritative
installed staged-tip producer. For this installed filesystem composition, the
ADR's authoritative predecessor/staged-tip CAS is the receiver-owned live code
tree at the serialized no-pending admission boundary: `PatchStore::installed_basis`
holds the writer guard and rejects queued patch/Git operations;
`DeviceHandler::installed_patch_basis` intersects exact runtime files/history;
`manage_patch_receiver` independently compares the signed base against current
runtime code at admission. The basis is an observation, not a lease: a concurrent
code change must fail that receiving CAS. No independent installed staging queue,
Git ref restore, or caller-authenticated JSON tip is claimed or introduced. The
preinstall staged row can differ and is deliberately not used as the installed
CAS base. ADR-0019 remains DRAFT; this maps its predecessor invariant to the
supported installed filesystem mechanism, not a policy-freeze claim.

## Failure and output semantics

The facade first obtains an authentic reserved emergency revoke acknowledgement
and separately reconciles the original configured stop. `RestoreOutcome` carries
both, including stop-reconciliation failure, even when code restore is refused.
No ack means `Unavailable`, not a synthesized closed/stopped claim. Missing LKG,
unsafe compatibility, changed authority, unknown operations and failed audit
writes do not rearm outputs. Exact code receipts remain historical; success leaves
promotion lifecycle `rollback_required` and output revoked. Completion publishes
its original-operation marker, matching-generation CAS and audit atomically;
repeated completion after reopen appends no audit, and a late superseded receipt
cannot change newer lifecycle state. Suppressed required writes are failures,
not successful transitions. The facade never
extends probation, retries to green, enables an output lease, or certifies that
private effects were reversed. Stop `None` and revoke durability uncertainty are
preserved and never presented as a durable stopped receipt.

## Evidence boundary

`restore_tests` exercises real Store transactions, actual patch signatures and
full-map preparation, immutable custody across reopen, independent generation
floors/burned gaps, audit rollback, fresh registration denial and late original
receipt custody. Its producer history/authority are explicitly component fixtures,
not native activation/probation qualification. Existing runtime
`installed_basis_tracks_live_aba_not_preinstall_staging_and_reopens` exercises the
real signed installed receiver CAS, stale-base refusal and retained preinstall/live
distinction. Neither alone is a native end-to-end automatic LKG restore proof.
The explicitly executed `operator_saga` retained-restore native tests join a real
healthy-stable generation 13, signed installed successor 14, authentic revoked
health failure, and automatic facade/Store reservation/receiver restore at 15.
They retain the original applied receipt and exact files, keep outputs revoked,
and reopen without another signature. Additional modes inject signed-retention
absence (signer failure after committed reservation), actual SIGKILL while the
signer is paused after that committed claim with independent Store reopen, and lost receipt custody
followed by newer lifecycle/current-LKG supersession. Missing-LKG and unsafe
compatibility controls require authentic fence/stop acknowledgement before refusal.
These tests require an explicitly built native `COGLET_TEST_COGLETD`; protected
rust-e2e CI executes all four with a zero-skip inventory. Gate/build authority is
fixture-owned; initial process handoff is test-owned and the successor changes
source/tree bytes, not executable behavior. They do not qualify private-state or
world reversal, generic Git restore, every SIGKILL cut, or the full M3 freeze.

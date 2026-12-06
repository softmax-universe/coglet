# Optimizer trusted-local operator embedding

This is a trusted-local, in-process host adapter. It is not a new Router wire
service, socket method, capability grant, second registry or remote basis
transport. The pure `coglet-optimizer` scheduler remains independent of Router and
engine crates. The Optimizer owns Factory tickets and `manage.patch` decisions;
the host adapter composes the existing Router kernel/Store and runtime producer.
Policy stays DRAFT; this is not full M3 qualification.

## Required invariants

- Authenticate the operator before reading a private installed basis. Actor and
  ticket strings are labels, never credentials. Both Operator evaluation routes read the
  OS UID from an existing accepted Unix stream and compare the protected UID pin;
  it does not accept a serialized UID or identity assertion. Same-UID processes
  are inside the existing trusted-local operator boundary.
- Provision `OperatorPin`, Factory verifying key, source/profile/output pins,
  exact build scope, explicit `PrivateStateReview`, replay corpus/prediction
  identities and supervisor clock outside candidate/request control. Exact
  manifest/code identity is NOT semantic private-state compatibility or receiver
  capability admission. The protected review is a separate assertion, not an
  automatic state-analysis mechanism.
- Only `Candidate::optimizer_build` creates a non-deserializable qualified build.
  It requires the existing R3 verifier's authenticated CI/tool/issuer evidence;
  integer-only fixtures and caller build records cannot qualify. Native replay
  independently executes the exact rewritten module, exact code tree, manifest
  and budgets from an isolated candidate recording. A different baseline manifest
  or extra guest-visible code file refuses. No live adapter is available.
- `FactoryResult` is independently signed by the protected Factory identity and
  binds the exact done result, ticket revision, candidate/base/repository/policy,
  executable, original proposal digest and gate/approval ceilings. Failed or
  cancelled tickets never become done. No ticket means no Factory authority claim.
- `AuthorityEpoch` retains revocation generation in the sole Store. Reopen reads
  the committed generation, not a caller counter. Use
  `Kernel::revoke_optimizer_authority` to advance it under the existing boundary
  fence and atomically audit it. Never reset the authority ID to evade revocation.
  Replacement configuration uses the newly read generation. Current authority is
  rechecked at admission, dispatch and immediately before installed signing.
- Native evaluation burns a durable content identity before execution. A failure,
  lost waiter or pending crash cannot be rerun by changing actor, policy revision,
  base, epoch, corpus, prediction or suite name. A repeated verify reads the retained typed evidence,
  not a new native execution. Observation errors/regression latch closed; expiry
  is never extended. Retain the Store, not a cloned/deleted attempt database.
- Only a passed native evaluation can qualify an exact recompilation for installed
  R3. Publication also requires the original receiver-created `InstalledPatchBasis`,
  retained exact reservation, strictly greater generation, one-shot dispatch signing
  claim, fresh publication/delegation authority, original staged-tip CAS and exact
  artifact retention. `sign_installed_and_retain` alone still refuses R3.
- Journal replay and protected fresh-world execution are distinct supported local
  gates. Human approval requires a separately pinned signed decision (below). No R3 smoke run or
  caller-supplied Python report is relabeled as either behavioral gate.
  Restart supervision, successor execution, retained-LKG automatic restore and the
  six final native acceptance gates remain separate work. No gate is rearmed.

## Suggested mechanism

### Exact Factory completion after native evaluation

For a ticketed proposal, the done certificate signs the complete deterministic
CBOR request, including the reports' actual checked times and evidence IDs. Do
not manufacture future reports to supply it before native execution. The existing
precompleted `evaluate`/`evaluate_world` routes still require a matching done
certificate up front; callers normally use `evaluate_pending_factory` or
`evaluate_world_pending_factory` instead.

These trusted-local routes authenticate the original OS peer, protected ticket
pin, scope, suite, same Store, epoch and fixed expiry, then burn and execute the
same one native attempt. They return `PendingFactoryEvaluation`, not promotion
or installed-signing authority. It is neither Clone nor Deserialize and exposes
only the real reports and a consuming completion method. Build the final propose
request from those reports and obtain the protected Factory issuer's signature
outside all Store writers. `with_factory_result` verifies the original pinned
key, exact ticket/revision/evidence, full build scope, done status, epoch, actual
report bytes and complete request digest, before moving the original live
clock/epoch/expiry/build/evidence into `OperatorAuthority`. A refusal consumes the
pending object; the durable attempt remains burned. No second evaluation,
recovered authority, report refresh or deadline extension occurs.

Kernel still checks policy, ticket gate/approval ceilings, freshness and the
complete request digest at admission and dispatch. Signed completion is not
policy acceptance. A selected approval reference may be included before Factory
signs; the independently pinned human decision can then be attached to the
returned original authority before admission. There is no human/Factory
signature cycle and no Factory authority to issue human consent.

The development-CI replay matrix exercises consuming attachment and terminal
refusal without claiming protected native acceptance. The separate compiled-world
Factory parent uses a DEV issuer over actual protected-world reports, then tests
changed-request refusal, audited admission and same-authority receipt replay
across Store connections, with no signing/reservation or live/ref movement.
Six independent native attempts exercise wrong signer, failed completion, wrong
full scope, digest, epoch and a valid Factory signature over altered report bytes.
Attachment refusals leave all sole-Store custody unchanged and expose no authority;
no nonexistent Kernel receipt is invented. Actual native evidence is retained
before attachment/admission assertions so a harness failure cannot silently discard it.
A separate ticketed activation control provisions only existing method scopes to
one exact actor/ticket in the original router and receiver Authorities. It keeps
one original OS-domain evidence owner through the actual native world/replay,
post-evaluation Factory signature, installed-basis CAS, signing and receiver
mutation. The applied provenance and admitted request receipts must retain that
exact ticket. Its original `hub.receipt` request uses the same ticket; an otherwise
authorized non-ticket scope must receive the existing privacy-preserving
`not_found`, not the operation's receipt. Raw applied observations are retained
before assertions, and successful terminal source retirement is required.
Two more independent compiled-world attempts authenticate signed Factory ceilings:
normal policy alone must accept their unchanged fresh reports, but a Factory-required
human decision absent from policy or a conflicting required suite must still produce
an audited rejection. They require no proposal/reservation/signing/dispatch or
receiver movement and preserve all non-audit/non-receipt custody exactly. No human
approval is synthesized to satisfy a Factory flag; these are negative ceiling controls.

These controls do not prove production Factory worker/UI operation, all required
evidence/ticket/approval negative controls or six-gate acceptance. In particular,
activation is not healthy probation or changed-epoch recovery.

### Signed human decision (trusted-local only)

Approval trust is absent by default. The protected embedding may configure
`Operator::with_human_approval_pin` with `HumanApprovalPin`: an independently
provisioned human-issuer verifying key (not the Factory key) and a lifetime ceiling
of at most five minutes. That issuer must authenticate the human decision out of
band; this library does not implement a human UI or infer consent from a UID,
Factory flag or approval reference. `sign_human_approval` is for that issuer, not
the Factory or guest. Test issuer keys are explicitly development-only.

After the one native evaluation, the issuer signs `HumanApproval` with the exact
actor/ticket, complete build scope, original propose correlation ID, approval
reference, native evaluation reference, stable authority ID/epoch, public
`human_approval_challenge()` and bounded issuance/expiry in the original clock
domain. The random challenge belongs to this live evaluated authority: equal
Store labels, report bytes or epoch numbers cannot import its decision into a
new authority. The statement is NOT a signature over every proposal byte.
`OperatorAuthority::with_human_approval` verifies and attaches one immutable
decision, retaining the original clock high-water/sticky faults and expiry.
The attached deadline narrows all authority checks AND all already-issued
installed qualifications; qualifying a candidate before attachment cannot leave
a signer with longer permission. Expiry equality refuses. Every approval callback
binds the retained original proposer; later promote and dispatch revalidate it.

`Kernel::revoke_optimizer_authority` advances the existing sole-Store epoch under
the boundary fence. This coarsely revokes the whole authority and its approval;
it is not selective approval-only revocation and does not undo an already sent
patch. Reconciliation/containment still uses original operation custody. There
is no decision registry, new grant, socket method, clock reset or evaluation
rearm. Retained-restore authority still cannot approve a proposal. Reopening
Store does not recover a dead Operator or human approval from retained reports.
The private signer-deadline fixture is component proof only; the native approval
parent separately exercises successful compiled-world apply and revocation before
promote/dispatch. Neither is complete six-gate or production-human-UI qualification.

### Explicit protected surviving-state review

Installed promotion requires an affirmative `OperatorPin.state_preservation`.
`PrivateStateReview` has no deserializer/default and binds every field of the
exact `BuildScope` (including source tree, destination tree, executable, manifest
and R3 evidence) and a nonempty bounded printable-ASCII review evidence reference.
The protected reviewer must explicitly choose
`PreserveSurvivingStateWithoutUndo`: the destination can consume surviving state,
and promotion preserves the retained LKG's ability to consume legitimate state
left by the candidate, without undoing private data or external effects.
`RequiresDataUndo`, `Uncertain`, absent review or any mismatched field refuses.
An exact reviewed-code allowlist, a passed replay, a Factory done certificate,
a human decision, or no migration file cannot supply this assertion implicitly.
The embedding authenticates/provisions the reviewer out of band; constructing
a Rust pin from remote strings is not reviewer authentication.

The original native attempt retains the review (including absence/refusal) in its
immutable evidence record, atomically with actual reports and audit. Compatibility
checks at proposal/promotion/dispatch require it. Installed qualification retains
the same immutable review and scope while sharing the ORIGINAL clock, high-water,
sticky uncertainty, epoch, fixed expiry and narrowing human-approval deadline;
both existing signing checks validate it. There is no post-evaluation review
attachment, report refresh, new gate, grant, registry or authority reconstruction.
Initial installation is distinct and cannot issue installed qualification.

Restore needs its own affirmative `RetainedRestorePin.state_preservation` for
the CURRENT failed base to the exact qualified retained destination. A forward
promotion review cannot authorize its inverse. Missing/uncertain/data-undo or
foreign review refuses creation of rollback-only permission. Kernel remains the
retained-build selector; this review cannot request another rollback commit.

This is a bounded explicit-review enforcement mechanism, NOT complete semantic
qualification. Component controls use explicitly labeled fixture assertions, not
production state-review evidence. The DEV-CI compiled replay matrix verifies
that actual passed replay cannot bypass a missing/refused/foreign decision and
that immutable evidence retains the original assertion. It does not execute a
protected-world incompatible-state program. The separate
`state::native_world_pass_cannot_replace_missing_uncertain_or_undo_state_review`
component parent compiles three distinct protected-CI guest builds and runs each
in a fresh actual Gridbot world with independent native journal replay. Despite
passing world/replay reports, missing, uncertain and requires-data-undo review
fixtures refuse compatibility and installed qualification without refreshing
reports. It retains original code/source/compiler/recipe, scope/review, native
request/result/archive blobs and pre-retirement audit before refusal assertions
in the caller-owned `COGLET_STATE_REVIEW_EVIDENCE` directory. Each case drops all
original authority/Operator users before terminal OS-source retirement. These
are explicit negative reviewer assertions over otherwise stateless pilots, NOT
a genuine incompatible-state program, an installed receiver transition, an
audited Kernel rejection or a retained code restore. Raw post-retirement audit
and whole Store snapshots are not retained by this component parent.

Receiver-created effective-grant
`InstalledManifestAdmission` still needs integration with the ORIGINAL promotion,
qualification and Kernel-selected restore; its weak receiver owner cannot be
carried through a retired-handler/cold-daemon handoff. No six native acceptance
gate, cold-authority recovery or policy freeze is claimed by this increment.

### Retained restore permission

`Operator::retained_restore_authority` creates a separate rollback-only local
authority. Protected `RetainedRestorePin` binds the exact qualified stable rebuild,
current failed base, repository, policy revision, actor/ticket, OS UID, sole-Store
epoch and original expiry. It does not reuse the stable build's historical base
or widen `OperatorAuthority` to arbitrary rollback. The accepted stream supplies
the OS credentials; serialized actor/ticket strings and old gate reports cannot
construct this authority. It is bounded by the original Operator's actor/ticket,
epoch, policy, failed candidate and expiry ceiling, and shares that Operator's
observation high-water and sticky uncertainty. Reauthentication cannot clear an
observed error/regression/expiry by creating a new permission object. Every
callback checks the existing revocation identity, trusted observation clock and
expiry; `now_ms` returns the single checked observation, not a second unchecked
sample. The embedding retains the Operator for its lifetime and supplies the
existing durable supervisor-clock anchor on process restart, never a resettable
per-permission clock or recreated regressed source.

This authority supplies only fresh exact code/state compatibility permission to
`restore_retained_lkg` and `check_promotion_probation_and_restore`. Kernel still
selects the retained stable snapshot and verifies its provenance, current failed
receipt/basis, burned higher generation, original staged-tip CAS and exact signed
bytes. Changed complete code, current base or policy revision refuses. This type
cannot authorize proposals, promotions, approvals, Factory tickets or any gate
report. Restoring code cannot undo data or world effects and does not re-enable
outputs. The component tests `retained_restore_authority_authenticates_exact_rebuild_and_only_rollback`
and `retained_restore_authority_expiry_and_clock_regression_are_fail_closed` do
not prove an applied restore receipt or the six final native acceptance gates.

### Fresh headless-world evaluation (Linux)

`Operator::evaluate_world` consumes a non-deserializable `QualifiedBuild` and
`NativeWorldSuite`, not a serialized pass flag, archive or Python report. The
embedding provisions the world/seed/assertions and `WorldDeployment` outside
request control. Deployment identity covers the complete fixed evaluator/SDK
source trees (including readable bytecode caches), setup template, dedicated
Python venv/dependencies, interpreter and actual daemon/replay binaries. The OS
stdlib/shared libraries and host are trusted. Files must not be group/world
writable. Identity checks detect drift; they do not defend against a malicious
trusted host changing and restoring code during execution.

The existing `OperatorPin.replay` field pins this world/deployment/seed identity
and assertion set; no second registry or wire schema is added. The same sole-Store
candidate/executable burn used by journal evaluation is committed before any
helper/native execution. Changing suite, source/tool identity, world, assertions,
actor or epoch cannot rerun a burned candidate. The helper gets a private
host-owned request/output directory, isolated Python environment, no inherited
credentials and the exact complete code tree/manifest/budgets/provenance. It runs
a fresh native daemon/world and independent guest and world replay. It has no
live deployment access. An EOF-only lifecycle watchdog kills the private helper
process group if its supervising host crashes; this pipe carries no installed
basis or authority. Normal timeout/error cleanup reuses the existing bounded
Linux supervisor, including its kill-before-reap PID/PGID custody.

The host verifies exact request/result/archive digests, complete archived code,
manifest and scope, then retains request, result and replay archive in the
existing immutable evidence store, atomically with the typed `HeadlessGame`
report and completion audit. One world attempt retains both `HeadlessGame` and
`JournalReplay` reports from the actual fresh episode and independent native
reexecution. `OperatorAuthority::reports()` supplies both to the unchanged policy,
which always requires journal replay; it does not execute the candidate twice or
rename a smoke run. A behavioral rejection still has an independently passed
journal replay, but fails the required world gate and cannot qualify installed
publication. Final clock/epoch checks occur after writer
acquisition and audit, before commit. Infrastructure failure, lost supervisor,
late/regressed clock or failed finish leaves the original NULL attempt burned.
A completed behavioral rejection remains rejected. No failure yields installed
qualification. Repeated verification does not execute the guest again.

Suggested component-proof command: `bash scripts/check_m3_world.sh`. It creates
private protected source/tool/venv copies under the runtime's managed `TMPDIR`,
installs only hash-locked dependencies exported from `sim/uv.lock`, compiles a
bounded real Rust pilot bound to its actual manifest identity, and constructs
the R3 Builder through protected live CI acquisition (no fixture CI envelope).
Fault-injection controls are isolated fixtures, not new candidate attempts in
one deployment. The command also explicitly executes ten joined native installed
controls (`tests/promotion/world_installed.rs`): a genuine live-CI R3 compiled
Gridbot candidate uses both authenticated world/replay reports, competes for one
receiver-created basis reservation and actually applies through encrypted
manage.patch; a Cartpole assertion failure is audited without signing or live
movement. Two further controls hold the real patch acknowledgement after receiver
application, cancel the dispatch observer, verify the detached driver relinquishes
its signer, and reconcile only the original actual receipt after reopening the
sole Store. Distinctive insert/audit aborts and suppressed receipt insertion must
reach actual receiver lookups without orphan receipt/audit rows. The original
attempt and evaluation bytes, one signing claim and one patch transmission remain
unchanged. A cached terminal acknowledgement still requires fresh authority:
independent post-activation source-error, regressed-clock, expiry and epoch
revocation controls refuse it. These checks retain the same live Optimizer clock;
they do not reconstruct authority from serialized reports, qualify receiver or
supervisor process restart, or repair a failed native evaluation.
The fifth control (`tests/promotion/world_restart.rs`) actually SIGKILLs/reaps the
host after authentic compiled-world application, then launches the stock native
daemon over unchanged custody. It verifies a new daemon identity, the identical
applied code/scope/activation/receipt, exact retained evaluation/build bytes and
all original audit records including refusals; outputs remain closed. It does
not reconstruct the dead host's Operator authority or claim healthy probation.
The named `world_restart::audit_and_receipts_survive_restart_atomically` gate
extends that crash composition with one actual ticketed Factory candidate. In the
same sole Store, compiled native evaluation precedes audit-abort/audit-ignore and
receipt-abort injection, rejected decision receipts, competing installed-basis CAS
and signed activation. The live owner records complete typed-row digests (including
BLOB bytes and duplicate rows, not just counts) for promotion/build/evaluation
custody and exact audit records before SIGKILL. Both killed-owner readback and cold
native daemon readback must preserve those bindings, the original ticket/context,
actual applied receipt, evidence and single signing/dispatch claims. A no-ticket
receipt lookup remains inaccessible after restart. The protected local observation
principal remains the original no-ticket reader; its identity is distinct from
the retained mutation ticket and ticket-scoped `hub.receipt` request. The ticketed
evidence session retires before the crash, so this is post-retirement receiver/custody
recovery only: original Operator authority is never reconstructed. The Factory
issuer and bootstrap are protected test provisioning, not production Factory UI
or worker qualification. The remaining rollback, policy and probation named gates,
real native Mac execution, final review and protected queue CI are still separate
requirements; this gate alone does not authorize a freeze.

The Gridbot receiver attestation binds the exact real mutation receipt,
complete code tree, executable and higher generation. Tampered revision/evidence/
timestamp/status requests refuse, and Store reopen replays the exact decision.
The initial bootstrap in this test harness still uses explicitly DEV-ONLY CI
metadata; the successor R3 build and world authority do not. These joined controls
are not the six named ADR0019 acceptance suite and do not qualify automatic
restore, live authority recovery after restart, healthy native probation, native
Mac execution or policy freeze. In
particular, the existing R3 publication CI inventory does not yet seal this
separate world target as the final six-gate acceptance proof.

The eighth control retains one genuine compiled Gridbot evaluation and calls the
original live authority's production `executable_policy`/`compatibility` boundaries
with an expanded-capability manifest or an additional state-migration plan. Both
code maps pass the existing structural code validator, but differ from the exact
protected reviewed tree. Keeping the old binding and rebinding to each actual
changed tree both refuse. Each changed identity also reaches actual Kernel proposal
admission and retains an exact rejected audit/receipt pair; no changed build is
imported. Complete sole-Store contents and receiver boundary remain unchanged
except those two pairs, with no reservations, signing or dispatch.
This qualifies exact reviewed-code substitution refusal only: it does not execute
or authenticate a replacement candidate, infer arbitrary state incompatibility,
prove admission-level rejection of a reviewed incompatible build, or undo data.
Those semantic/migration qualification gaps remain explicit.

The ninth control uses `SupervisorEvidenceSession` and
`Operator::new_with_supervisor_clock`, binding the original authority to the same
sole Store and real OS boot/continuous-ms domain. The session uses the EXISTING
supervisor clock anchor and committed write-ahead pending guard; no second clock
registry or authority-report recovery is introduced. Callback sampling serializes
behind a local mutex and only READS the committed guard/anchor, so it can execute
inside an existing Store writer without writer reentry. Boot drift, regression,
sampler/read errors or guard uncertainty latch refusal. Pending remains committed
through every source user, including installed qualification and restore permission.
Connection reopen retains the same live Operator/source, not a fresh Instant.

Retire ALL source users before consuming `session.finish(&mut store)` on the
bounded executor outside a Kernel/Store transaction. Reference accounting refuses
retirement while any callback can run. Healthy retirement samples under the writer
and atomically commits high-water/audit/guard release; fault or failed audit leaves
fault/pending terminal. Drop and SIGKILL never release pending. A new sampler/session
cannot recover an abandoned clock. Ordinary `Kernel::promotion_time` observations
are mutually exclusive with this session; native probation's separate durable
claim/clock is unchanged. The installed activation control retains the owner through
its actual applied receipt, then drops the original Operator, authority and signer
before terminal `finish`. It requires the original pending guard to clear with an
atomic retirement audit and a same-epoch nonregressing clock observation; no
replacement candidate authority or native re-evaluation is created.

A separate compiled candidate control corrupts only the retained supervisor
high-water after native evaluation and installed admission, before signing. The
unchanged original OS-domain source must refuse; no signer or transport poll may
run, and complete non-clock custody plus the receiver's applied receipt must stay
unchanged. After every source owner is dropped, retirement must retain pending
and latch faulted, and a fresh Store connection must refuse another source session.
This is explicit retained-guard corruption, NOT an actual changed OS boot epoch,
probation recovery, or diagnosis of earlier initial-probation failures.

Private clock tests cover actual SIGKILL, reopen, source lifetime, audit failure,
injected epoch/regression/sampler refusal and real OS-domain writer-safe reads.
These controls do NOT qualify changed-epoch native probation recovery, seamless
host authority restart, or arbitrary concurrent promotion-time observers.

The existing receiver unconditionally revokes its output gate before applying a
code patch (`../coglet-runtime/src/manage_patch_receiver.rs`). Even a gate never enabled before the
patch is now consumed: `enable_output_lease` must refuse in that same daemon.
Do not reset/rearm it to obtain healthy probation. A genuine cold lifecycle must
retain code/stop/clock custody and obtain authentic authority without reevaluating
the burned candidate. `tests/promotion/world_lifecycle.rs` now keeps the genuine
Operator/authority and its original clock alive in a trusted Optimizer parent
across a real stock native receiver cold lifecycle. These lifecycle controls now
use one retained `SupervisorEvidenceSession` through stable qualification, the
separately burned rejected/successor attempts and rollback permission; no
Instant-relative source is recreated between those stages. Each distinct build's
original fixed 60s expiry is pinned before its one native evaluation, and restore
permission retains the failing successor's same expiry. The owner is deliberately
not retired at child teardown: pending remains, and no host-death recovery or
changed-supervisor-epoch native proof is claimed. While the receiver is stopped,
a temporary in-process handler produces the opaque installed basis without binding
an endpoint; after dropping it, `/proc/self/fd` must show no retained WAL owner
before native launch. The original applied receipt and code survive a different
daemon identity, original-stop reconciliation and enable of only the fresh Closed
gate. The tests require actual current native observations to qualify the full
unchanged probation window and retain the exact qualified code as LKG; an
initial refusal or diagnostic capture is NOT successful OS-domain qualification.
Successful completion here is idle healthy probation;
it does not claim new Gridbot actions during that probation window.

A distinct compiled action-ID variant then passes its own single fresh world/replay
attempt and applies in a stock native receiver. A reversed-direction executable
remains an independently rejected negative control; it is never reattempted with
weaker assertions. The successor's consumed gate is not rearmed: its stock receiver
is retired/reaped, and a fresh exclusive trusted-local in-process embedding starts
with a Closed gate and the identical applied receipt. The SAME successor Operator,
authority and original monotonic source remain live. The old stable generation's
health pin is refused. Three actual native guest-return failures in the installed
shared RuntimeService reach the unchanged step-failure limit exactly; retained
producer health remains Enabled/Running and the durable reason is probation_limit,
not runtime_fault_or_uncertainty. The test injects no counters: the compiled pilot
returns nonzero for an incomplete existing game event payload, and the ordinary
durable engine attempt writes each aborted journal and counter. Each successor
first commits a terminal no-op, so committed and attempted counters are actual
native outcomes too. An independent candidate/Store branch tightens only the
runtime-supported effective compute allowance to 1 (never above the installed
manifest), obtains a real native compute abort, and reaches the unchanged budget
violation limit exactly at 1. Both branches require restoration of the retained stable code with
actual receipts. Declared and effective budgets are retained separately; no new
manifest allowance or policy threshold is introduced. The exact installed engine
is prepared before the single probation start, not during its measured deadline.
This direct host
entry deliberately does NOT prove authenticated surface ingestion, source leases
or native scheduling; it supplies no action grants and emits no effects.
The failed candidate's original Operator/clock issues rollback-only permission for
a genuine exact stable R3 rebuild, and Kernel-selected retained LKG restores at a
greater generation with the failed-current base and matching actual receiver
receipt; outputs remain revoked. This proves code custody, not reversal of private
data or world effects. The whole in-process proof runs in an owned child whose
process group is killed before leader reap and custody removal, so producer
listener threads cannot retain deleted WALs after the test.

A separate candidate/Store native timeout control deliberately misses the original
100ms supervisor health deadline before the unchanged 1000ms probation window.
A fresh enabled native observation cannot rescue that gap, and no LKG is retained.
This is a real elapsed-time overrun, not exact-millisecond timeout equality.

These joined LKG/restore/timeout controls remain separate from the six exact ADR0019
acceptance gates. Complete timeout-equality/all-counter, capability/state compatibility and
other authority controls, final exact-head independent review, protected native CI
and merge-queue landing are still required before any qualified policy freeze.

### Native journal evaluation and publication

`Candidate::optimizer_build` validates the complete code map before constructing
its private, non-deserializable `QualifiedBuild`. Wasm/provenance validation is a
pure property of those immutable files and the unchanged 64 MiB decoded-code
ceiling. `OperatorAuthority::executable_policy` still performs fresh compatibility
(original clock, epoch, expiry, approval deadline and protected state decision)
and exact complete-tree equality on every call; it need not parse identical Wasm
again inside the health-freshness window. Neither generic eligibility callbacks
nor receiver-side validation is removed. This hoists structural work only: it does
not establish a native timing pass or permit reuse of an earlier authorization.

1. Open the existing sole `Store` and `AuthorityEpoch::open` with a stable protected
   authority identifier. Construct the existing R3 `Builder` from protected pins.
2. On a bounded blocking executor, compile the exact source, call `optimizer_build`,
   and provision the operator-reviewed compatibility and `NativeReplaySuite` pins.
   The corpus consists of authorized isolated recordings of that complete bundle;
   selection is not delegated to candidate output. The source ancestry and native
   WAMR implementation must be pinned with the host build. No live deployment is
   required to compile or test this embedding.
3. Call `Operator::evaluate` with the already authenticated accepted local stream,
   build and suite. It uses the same Store for attempt/audit custody, releasing the
   writer during native execution. Keep the returned `OperatorAuthority` pinned
   in the embedding. Do not reconstruct a passing service from serialized reports.
4. Keep that ORIGINAL authority and obtain `DeviceHandler::admit_installed_patch`
   for the complete qualified code map against its original authenticated receiver
   basis. Attach the resulting `Arc<InstalledManifestAdmission>` once with
   `attach_installed_manifest`; missing or foreign admission refuses installed
   qualification. Use its report at propose and the actual opaque basis at promote.
   Kernel compares the witness to that basis before reservation. Pass the same
   authority to dispatch. Within the existing one-shot boundary preparation
   callback, qualify the exact recompilation and call
   `sign_reserved_installed_and_retain`. The blocking builder checks the original
   reservation metadata, full scope and native evidence reference, then rechecks
   receiver currentness OUTSIDE its retention writer. Publication is not activation.
5. Supply a trusted supervisor observation callback with the existing durable
   clock identity/high-water. It must be bounded/local and must not reenter Kernel,
   acquire Store writers or perform network I/O from authority callbacks.

## Verification boundary

The trusted-local host explicitly enables the default-off `optimizer-operator`
feature; the default Router build does not link the native evaluator. The required
`r3-qualification` feature enables it and `check_r3.py --publication` requires both
the complete build suite and the named installed publication proof before sealing.
`cargo build --locked -p coglet-transform --bins` prepares the real transform and
native smoke evaluator. `cargo test --locked -p coglet-hub --features optimizer-operator --test build` exercises
operator UID, exact bindings, Factory signature/done status, revoked epochs,
clock regression, terminal evaluations and wrong-environment refusal.
`cargo test --locked -p coglet-hub --features optimizer-operator --test operator_saga
installed_r3_uses_authenticated_operator_and_exact_native_evaluation` composes a
real signed receiver basis and one-shot reserved installed-R3 publication. Its
boundary revokes the receiver delegation AFTER retention and returns authentic
signed bytes; the dispatcher must refuse before its first-send claim. It also
checks missing admission before burn and refuses foreign/replacement attachment.
It does not claim apply, restart, probation or world-effect results. Optional
`COGLET_INSTALLED_ADMISSION_EVIDENCE` retains selected raw, typed hub/receiver SQL
snapshots (independent per DB), including code/evaluation blobs; this is not an
atomic cross-DB snapshot or a dump of every custody source. Test CI metadata is
explicitly DEV-ONLY; hosted protected R3 qualification remains the real CI gate.

### Receiver lifetime and remaining native composition

New-effect receiver I/O runs outside ALL Store/Kernel/service locks: before the
promotion signer, after it returns and before first send, and before the retained
restore signer/first send. Original-operation receipt classification and transport
polls never demand a live pre-effect receiver. The legacy non-basis admission API
may retain a component unsigned intent, but cannot open installed NEW signing.
Unsupported `PromotionAuthority` implementations deny manifest admission by default.
After unlocked receiver I/O, promotion and restore refresh their original hub
eligibility before invoking the signer, without reclaiming signing or refreshing
reports. Restore also fences the complete subsequent build/compatibility/code
callback sequence: rollback authorization and registration expiry are checked
again before signer invocation, under one nonregressing observation high-water.
An uncertain or regressed sample cannot be rescued inside that sequence. The
actual builder retention writer also checks both original ticket
contexts and current role/repository/policy identity. The post-claim authority
revision regression is a component control, not the complete native held-receiver
wait/ticket-tombstone race matrix, which still requires qualification.

Restore permission needs its OWN reverse manifest admission and protected reverse
state review. Kernel binds it to the actual failed-current basis and selected LKG
files before burning; no caller-selected commit is introduced. Neither attachment
replaces the original clock, high-water, epoch, consent challenge or expiry.

A weak receiver witness intentionally dies with its original owner. Retaining a
temporary receiver only for observation, dropping it, then signing through a cold
daemon refuses. `installed_r3_applies_with_original_live_receiver_admission`
adds a DEV-CI WAT/replay component with real encrypted same-owner apply, matching
receipt and producer attestation. Its original witness correctly refuses new
effects afterward while original-operation receipt reconciliation still succeeds.

The explicit `world_lifecycle::native_world_same_owner_apply_qualifies_healthy_lkg`
control joins a Rust-compiled world/replay attempt, original receiver admission,
one real signed/apply operation and actual weak-owner retirement plus release of
the original runtime's existing exclusive WAL lock. A nonmutating `File::try_lock`
probe uses the same platform lock as `DurableStore`, never opens a runtime service
or repairs a torn tail, and refuses missing files and IO errors. Same-process and
killed/reaped-child writer controls bind that observation to the actual runtime
writer; portable APIs alone are not evidence of actual Mac execution. The world
executor still uses the Linux-only `build::process` supervisor; its non-Linux
path returns `Denied`. The portable lock probe does not remove that limitation.
An actual arm64 Darwin strict-supervisor experiment reached the unreaped-leader
custody control but failed three positive execution/resource tests: setting the
unchanged 512 MiB `RLIMIT_AS` returned kernel `EINVAL` (22), leaving the limit
unchanged. CPU/file-size probes alone do not establish equivalent memory bounds.
The attempted Darwin execution path was not adopted; do not turn this into a
permissive resource-limit fallback or count fail-closed negative tests as Mac
native acceptance. The Linux supervisor additionally tests exact capture limits,
EOF versus process exit, missing-stdout cleanup, descendants holding the pipe,
and actual inherited CPU/address-space/file-size limits.
It then uses cold native daemons, with each fresh Closed gate
enabled only once under its own original stop obligation, to qualify healthy LKG.
The SAME original Operator, authority, epoch and OS-domain source remain live.
Its installed probation sends one schema-valid Gridbot event through the actual
UID-bound surface and stock native scheduler, observes the emitted action, and
requires attempted/committed counters to advance from zero to one while all
failure counters remain zero through a current healthy completion. This proves
publication, not physical-world execution or result delivery. This LKG-only control
does not itself prove restore, crash recovery, Mac execution or final acceptance.
`world_lifecycle::native_world_surface_lkg_then_budget_equality_restores_retained_code`
joins that surface-driven stable LKG to a distinct compiled successor, native
budget-threshold equality and an actual higher-generation retained-code restore
receipt. The retired stable receiver's surface is not reused by the successor;
its no-adapter cold composition retains the same effective grants. Deliberate
budget failure still uses the direct installed-host seam, not surface-qualified
failure injection; private-state preservation remains a protected fixture assertion.
An initial composition failed at cold `recover_closed` before probation; its
reports/applied receipt and failure log remain separate evidence, not retroactive
success. Do not repin, reconstruct authority or rearm a consumed gate.

Probation clock refusal diagnostics retain the ORIGINAL final-writer comparison
in the existing local audit's `clock_comparison` object. Supervisor/producer boot
identities, original milliseconds, checked age (null for a future producer), pinned
health timeout, reducer high-water, and individual refusal predicates distinguish
age equality from epoch/future/regression refusals. Decimal strings preserve full
integer values. `eligibility_micros` measures only the immediately preceding
begin-eligibility or previous-pin validation with `Instant`; it is a diagnostic
duration, never an authority clock, deadline, or substitute health sample. The
health predicate and final OS-clock sampling position are unchanged. Only an
already refused check constructs this evidence; the existing reserved revoke must
acknowledge before its history/audit transaction can retain it. Revoke refusal or
audit failure keeps the unresolved guard and cannot publish the diagnostic. No
new table, wire reply, grant, replacement observation, or retry is introduced.
Component tests check single sampling, just-before/equal timeout, future/epoch
refusal, pre-ack absence, failed-ack absence and audit-fault atomicity.

A prior complete native attempt at `0acf9689` stopped at successor probation
begin with `health_clock_epoch_or_age` after stable LKG; its threshold guest and
restore were not reached. That attempt lacked the final supervisor comparison and
cannot retrospectively establish which clause failed. A new instrumented attempt
has its own Store/build/one-use authority and outcome; it never repairs or relabels
the old refusal. A captured initial-LKG refusal is also not proof of a later
successor or restore failure: distinguish those phases in retained evidence.
Final eligibility work is charged against producer-sample freshness, never hidden
by moving the comparison earlier or sampling a replacement after refusal.
Historical successful restores likewise do not establish a pass
for a different source head. The six-gate freeze and actual Mac proof remain
unqualified until their independent requirements are executed.

Restore readers must use the ORIGINAL `RetainedRestoreAuthority::installed_basis`
with its reverse scope and shared original clock/epoch/expiry. The forward
Operator remains pinned to its pre-promotion base and correctly refuses the
failed-current tree; this is not permission to change that forward pin.

`world_installed::native_world_supervisor_authority_epoch_refuses_original_reports`
keeps the original compiled-world authority and live OS-domain session, then uses
`Kernel::revoke_optimizer_authority` under the existing boundary fence to advance
the retained Optimizer epoch. The original reports and proposal must refuse,
without signing, receiver movement or authority reconstruction. The revocation
itself is audited; once the authority clock is revoked, new admission cannot
fabricate a rejection timestamp or receipt and must leave request custody unchanged. This tests the
supervisor's Optimizer authority revision, not an OS boot/session rollover.

Explicit private-state assertions alone do not establish a genuinely incompatible-state
program or semantic data rollback. Additional component controls distinguish these
boundaries:

- `world_installed::native_world_ungranted_action_refuses_evaluated_candidate` and
  `world_installed::native_world_ungranted_subscription_refuses_evaluated_candidate`
  each provision a distinct original receiver whose catalog knows the capability
  but whose immutable guest grants omit it. The exact compiled Gridbot candidate
  passes protected native world evaluation and independent replay without a code
  substitution. Actual receiver admission then refuses. A passing policy proposal
  remains only a proposal: installed reservation preflight refuses without an
  installed-manifest witness, generation allocation, signing or dispatch. Complete
  receiver/Store contents and installed provenance remain unchanged by that refusal.
  This early API error is not an audited promote-rejection receipt.
- `compiled_state::native_compiled_state_pair_refuses_forward_and_independent_reverse_review`
  builds two Rust pilots with identical manifests and actual qualified R3 code.
  Disposable native Runtime pairings prove V1 consumes V1 state, V2 consumes V1
  and commits V2 state, V2 consumes V2, and retained V1 rejects the unchanged
  candidate-produced V2 bytes before emitting. The reverse abort preserves all
  input files and their hash. Exact compiled bytes/provenance are used without
  rewriting provenance digests. The protected test embedding cites this real
  execution matrix in its forward `RequiresDataUndo` decision, which prevents
  compatibility/installed qualification despite passing native world/replay.
  A separate reverse scope/review refuses retained-restore authority under the
  same original epoch/clock/expiry. These are disposable semantic pairings and
  test-owned review decisions, not automatic program analysis, an installed
  unsafe candidate, Kernel LKG selection or an executed rollback. The control
  never approves the incompatible candidate merely to manufacture a restore.

Qualification builds retain the exact rustc inputs as deterministic `gzip -n`
archives in the complete pinned source tree, with original/archive hashes, byte
lengths and decoding metadata in the compiler recipe. Each archive is round-tripped
against the actual compiler input before any build/code-tree pin is created. Raw
compiler inputs remain separately available to the test evidence owner. This is
lossless qualification-source packaging, not a new runtime transport, omitted
source, changed provenance digest or relaxed frame/resource ceiling. The original
unpacked Gridbot integration attempt failed at actual producer attestation because
its applied-provenance reply exceeded the unchanged 64 KiB frame. That failed
attempt is not retroactive success; packed candidates use fresh complete code
identities/Stores and their original authorities/deadlines.

### Joined Gridbot promotion gate

`world_installed::gridbot_candidate_promotes_after_native_evaluation` adds
unconditional complete native scope/report/acquisition assertions to the original
compiled Gridbot path. Both headless evaluation and independent replay must pass
for the exact complete code and policy. It observes separate proposal and installed
reservation cuts: neither can change any actual receiver SQL, complete basis or
transport request; reservation must not already retain a signed build artifact.
Only the original installed boundary signer can apply the candidate. The resulting
complete receiver code equals the reviewed code, its applied generation increases,
and the exact original evaluation reference binds the signed artifact. A real
producer attestation must match the original receiver mutation receipt and applied
provenance. Existing concurrent CAS and admission audit/receipt fault controls
remain on that same one-evaluation path. No healthy probation, remote Git
publication, physical effect or Mac qualification is inferred from activation.

### Joined Cartpole rejection gate

`world_installed::cartpole_candidate_rejects_failed_evaluation` replaces the
narrower Cartpole applied-provenance component with additional joined assertions;
its name alone is not qualification. It requires one actual Rust-compiled native
Cartpole run with a protected `minimum_actions=17` assertion over 16 steps. The
behavioral gate must reject specifically `minimum_actions`, while actual
independent journal reexecution passes. Both original authority reports, their
complete build/policy scope, the retained acquisition result, and all three
content-addressed acquisition blobs are checked even without an artifact-output
environment variable. Failed world evaluation cannot qualify installed signing.

Required invariant: rejection changes only one audited decision and its exact
request/context/response receipt. Complete typed SQL contents (including
WITHOUT ROWID tables) must otherwise remain identical: no local live/ref,
proposal, allocator, evidence, signing or outbox movement. The original receiver's
SQL, complete code/tree/applied provenance, high-water, identity, reader and
grant/delegation generations and dispatch requests remain identical. Receipt-only
reconciliation after sole-Store connection reopen is byte-exact and adds no
writes, using the original live authority rather than reconstructed authority or
another candidate evaluation. Rejected audit retains the installed policy revision
and no proposal/evidence references; the exact retained request binds the gates.
Suggested mechanism: the proof's typed-row snapshots and per-table diagnostic
hash inventories; equivalent complete comparisons satisfy the invariant.

This gate covers trusted-local Store/ref custody and the actual installed
receiver, not remote Git publication or process-crash authority recovery. A local
Linux pass is not actual Mac proof, protected hosted acceptance or permission to
freeze. The other four named gates, held-receiver ticket-tombstone race matrix,
actual Mac execution, final whole-branch independent approval and protected merged
queue CI remain prerequisites for qualified freeze.

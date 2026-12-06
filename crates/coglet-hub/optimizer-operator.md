# Optimizer trusted-local operator embedding

This is a trusted-local, in-process host adapter. It is not a new Router wire
service, socket method, capability grant, second registry or remote basis
transport. The pure `coglet-optimizer` scheduler remains independent of Router and
engine crates. The Optimizer owns Factory tickets and `manage.patch` decisions;
the host adapter composes the existing Router kernel/Store and runtime producer.
Policy stays DRAFT; this is not full M3 qualification.

## Required invariants

- Authenticate the operator before reading a private installed basis. Actor and
  ticket strings are labels, never credentials. `Operator::evaluate` reads the
  OS UID from an existing accepted Unix stream and compares the protected UID pin;
  it does not accept a serialized UID or identity assertion. Same-UID processes
  are inside the existing trusted-local operator boundary.
- Provision `OperatorPin`, Factory verifying key, source/profile/output pins,
  compatibility scope, replay corpus/prediction identities and supervisor clock
  outside candidate/request control. Exact build identity is not semantic state
  compatibility. Installed transitions require an explicit `PrivateStateReview`
  pinned before evaluation and retained with its immutable evidence: missing,
  uncertain, data-undo or mismatched full-build decisions refuse. This protected
  assertion is not automatic program analysis or an incompatible-state native proof.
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
  Attach an exact receiver-created `InstalledManifestAdmission` once to the original
  authority. New publication checks its original receiver outside Store writers,
  then rechecks exact reservation, original ticket contexts, current policy and
  registration under the signing writer before both issuer and patch signatures.
  A replacement receiver or equal-code ABA cannot refresh the witness. Historical
  receipt reconciliation does not require the pre-effect basis still to be current.
- `evaluate_world` acquires genuine isolated Gridbot/Cartpole behavior plus independent
  native replay from protected `WorldDeployment` source/tool/environment pins. It uses
  the SAME sole-Store burn and original clock/epoch as journal evaluation, retaining
  request/report/archive bytes atomically. A rejected world can still replay exactly.
  Installed qualification additionally requires BOTH passed world/replay reports,
  the original receiver's manifest admission and exact explicit state review.
  A passing replay never rescues rejected behavior. Restart, healthy probation,
  restore and the complete six-gate freeze remain unqualified. No rearm.
- Ticketed work uses `evaluate_world_pending_factory` (or journal equivalent) before
  the Factory signs the actual proposal. The non-deserializable pending object has no
  promotion/signing API. `with_factory_result` consumes that original live object,
  checking the pinned signature and exact ticket/build/epoch/report/request digest;
  it never reconstructs authority or extends expiry. Human approval remains refused.
  `bash scripts/check_m3_world.sh` is required Linux component proof, not Mac or M3
  acceptance; protected publication CI retains its exact single-test log.

- `RetainedRestoreAuthority` shares the ORIGINAL Operator's clock/epoch and cannot
  extend expiry. It requires an exact inverse build, separate reverse state review
  and one-time receiver witness; only Kernel selects retained LKG. This is not a
  native restore qualification or Operator-host crash recovery. Fresh pre-signer
  checks alone do not prove callback-entry linearization against concurrent revoke.

## Suggested mechanism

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
4. Use its report at propose and the runtime's opaque installed basis at promote.
   Obtain receiver manifest admission over the exact candidate and attach it once
   before installed qualification. Pass the same authority to dispatch. Within the existing one-shot boundary
   preparation callback, qualify the exact recompilation and call
   `sign_reserved_installed_and_retain`. Retain/transmit/reconcile the resulting
   patch using the existing command/receipt path. Publication is not activation.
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
real signed receiver basis and one-shot reserved installed-R3 publication. It
observes actual encrypted receiver application and matching producer/receipt custody,
not healthy probation, automatic restore or compiled-world acceptance. Test CI metadata is explicitly
DEV-ONLY; hosted protected R3 qualification remains the real CI provenance gate.

The explicitly selected `operator_saga` tests
`gridbot_candidate_promotes_after_native_evaluation` and
`cartpole_candidate_rejects_failed_evaluation` reuse that receiver/dispatch path
with compiled Rust pilots and authenticated protected-CI acquisition instead of
DEV-only build metadata. They require the same protected world environment as
`scripts/check_m3_world.sh` plus an explicit `COGLET_M3_EVIDENCE_DIR`. The protected
local Factory signer completes the exact proposal AFTER native world/replay;
receiver scope, reservation, rewritten executable, applied attestation and receipt
remain independently checked. Raw acquisition blobs and the audit observation are
retained before temporary Store cleanup. These two Linux tests alone are not
six-gate acceptance, durable clock/authority recovery, native Mac proof or freeze.
Run them with `COGLET_M3_EVIDENCE_DIR=/absolute/retained/output bash
scripts/check_m3_installed.sh`; the wrapper also runs the original world component.

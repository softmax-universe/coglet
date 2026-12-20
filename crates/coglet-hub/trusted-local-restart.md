# Trusted-local Optimizer restart composition

`kernel::promotion::local_restart::ManagedDaemon` is a shipped host-library
utility for an authenticated Optimizer embedding. It is not a router wire
service, a process-wide restart loop or a new source of patch authority. The
Optimizer still owns Factory tickets and applying/rolling back `manage.patch`;
the Router still owns realtime routing/presence and its sole Store.

## Required invariants

- The trusted embedding authenticates the operator and exact actor/ticket scope.
  Actor strings are not authentication. Provision one exclusively managed,
  single-target foreground daemon, its exact executable/configuration, and a
  protected producer socket with trusted ancestors. UID authentication does not
  prove that a socket belongs to a particular child; that association belongs to
  the embedding. Shell wrappers, daemonizing processes, hostile same-UID code and
  multi-target process retirement are not supported by this utility.
- The owner accepts only a `Child` it spawned, never a request-supplied PID. It
  authenticates original applied evidence and a clear attempt sample, and requires
  a same-daemon drained, revoked acknowledgement with acceptable retained custody
  before killing/reaping that child. A sample is not atomic with guest entry:
  restart must refuse unresolved attempts, never clear them to make progress.
- A replacement is launched at most once, including after spawn/readiness failure.
  The original Authority, installed WAL, signed artifacts and router Store stay in
  place. The old process must be reaped and every inspecting WAL handle dropped
  before launch. No socket/WAL deletion, new registry or authority rebinding occurs.
- Recovery must authenticate a different daemon with byte-equivalent applied
  provenance, a Closed gate and clear attempt fence. Reconcile the exact ORIGINAL
  stop, not `none`, a future stop, or an arbitrary stop ID. Only then request the
  fresh authorized start. Retain the same start ID and future stop binding across
  failures/cancellation; the producer independently checks live authority and WAL
  collisions. The future stop binding must match the operator-provisioned
  replacement profile, not merely a caller-chosen string.
- Enable is a separate explicit boundary, authenticated through the existing
  producer method. It verifies exact code/generation/daemon/custody and Running,
  Enabled, clear health. The producer alone grants its new Closed gate. Nothing
  resets/rearms a same-daemon Revoked/Uncertain gate, extends a deadline or retries
  an unknown guest. A failed/lost enable reply is uncertainty, not permission to
  restart again or issue a new operation ID.
- Dropping an owner kills/reaps only its child as a resource cleanup fallback.
  Drop is not an authenticated revoke, stopped receipt or physical-output drain
  proof. Explicit `retire` obtains authenticated revoke/drain before retirement;
  it too does not invent an applied lifecycle stop receipt.

## Suggested mechanism

The embedding serializes a single owner and provisions `AppliedClient`, the
original `EmergencyClient`, expected device identity and future emergency binding.
The Rust calls are:

1. `ManagedDaemon::spawn(&mut foreground_command)`.
2. After the signed installed patch has applied and revoked this daemon's gate,
   `retire_for_restart(applied_client, device, original_stop_client).await`.
3. Optionally inspect the retired WAL; release all its handles. Call
   `launch_replacement(&mut replacement_command)` once. Observe readiness under an
   embedding-owned bounded deadline, without repeating spawn on failure.
4. `recover_closed(&session, &future_stop_client, original_fresh_start_id).await`.
   This reconciles the original stop and applies the fresh start while keeping
   output closed. A queued/refused/unknown result is not success; explicit receipt
   reconciliation retains the same ID, not a new attempt.
5. `enable_recovered().await`, then use the normal durable probation supervisor.
   There is no automatic health retry, probation deadline extension or LKG restore.
6. If a trusted-local embedding must reopen the runtime to obtain its next
   `InstalledPatchBasis`, call `retire(&future_stop_client).await`, then reopen the
   unchanged custody in-process. A socket attestation cannot manufacture a basis.

The in-memory owner is not a crash-durable OS service manager. If the embedding
itself dies, service supervision and explicit original-receipt recovery remain
operator responsibilities; reconstructing an owner from an arbitrary live PID is
not supported. This is intentionally narrower than a general multi-target daemon
supervisor or a cross-process InstalledPatchBasis transport.

## Named tests and remaining boundaries

`operator_saga::managed_restart::managed_restart_native` uses the shipped owner
for actual child retirement/replacement and the shipped recovery/enable methods.
It retains stale-daemon, same-daemon revoked-gate, original-stop and reused-stop
controls. The installed generation-13 patch contains different Wasm from the
initial no-op guest. The stock replacement daemon executes it through authorized
pause/step; after exclusive WAL reopen its committed guest marker, replacement
hash and nonzero measured compute must be present. Original stop/start resets the
pause before output enable. Real-clock healthy probation still uses the unchanged
pinned deadlines; it observes health between explicit guest turns, not a continuous
workload. After retiring the stock native daemon, the trusted embedding obtains the actual
stable generation-13 basis, admits AND dispatches the original-scope generation-14
successor, verifies a genuinely different executable, and executes that Wasm via
native `manage.step`. Its committed journal must contain the new guest's marker,
nonzero measured compute and the replacement executable hash. Original-ID step
retry returns the same receipt without another journal entry. Admission alone or
a comment-only source change cannot satisfy these assertions.

`operator_saga::managed_restart::managed_restart_missed_health_native` preserves
the deliberate 100ms missed-observation containment control with no stable/LKG or
code restore. `local_restart::tests::drop_reaps_only_owned_child_and_unprepared_launch_is_denied`
checks exact child ownership/reaping and denial before a handoff.

Gate/build authorization in these integration fixtures remains fixture-only;
this is not installed R3 qualification, production Optimizer authorization,
physical-output qualification, automatic retained-LKG restoration or all six M3
acceptance gates. Successor Wasm execution in the trusted-local embedding is
separate from a restarted daemon's output enable/probation. Policy remains DRAFT.
Commands and the protected native selectors are in [operator-saga](operator-saga.md).

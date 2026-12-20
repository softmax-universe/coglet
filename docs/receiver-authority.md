# Initial receiver Authority provisioning

`coglet provision-receiver --plan /private/receiver-plan.json --output /private/new-receiver.db`

This trusted-local command fills the receiver-side gap after retained-key
`coglet-hub register-coglet` registration. It neither signs nor generates any
identity. Run it as the receiver owner, with an owner-only plan (0600) and output
parent directory (0700). Use a new output path; do not delete or replace a live
Authority DB to make this command pass.

## Required invariant

The plan's hub and device are the existing public identity pins used by the
receiver startup configuration. The actor is the exact operator principal sent
in router request context (normally `hub:` followed by the retained hub's public
ID), not a wildcard. The command provisions only that actor with `ticket: null`.
No ticket, observer, global-target or implicit health grant is created.

Each target's delegation must be the original public signed delegation emitted
by retained-key registration (`registration.delegation`), with the same hub,
device and coglet. No device key export, replacement key, test issuer or new
signature is needed. `methods` is an explicit finite selection from that signed
delegation, using current protocol names. Every enrollment and scope grant has
that exact coglet target, the plan's positive grant generation and absolute Unix
expiry; expiry cannot exceed the delegation. Grant and delegation generations
are independent. The command retains the original proof without rewriting it.

## Plan shape

The private JSON object has exactly these fields:

- `hub`: existing 64-lowercase-hex hub public ID.
- `device`: existing 64-lowercase-hex receiver public ID (Keychain-held key stays
  in Keychain).
- `actor`: exact protocol `hub-context` actor.
- `grant_generation`: positive integer matching the router's approved peer grants.
- `expires`: future Unix seconds, no later than any selected delegation expiry.
- `targets`: 1–64 objects, each containing exactly `coglet`, `methods` and
  `delegation`. `coglet` is the retained `coglet:<public ID>`;
  `methods` is 1–64 distinct current protocol methods, and `delegation` is the
  original signed object. Repeat for Face and browser-work, with their own
  retained identities and proofs. Duplicate coglets/methods fail closed.

The existing `register-coglet` output supplies `registration.coglet`,
`registration.delegation`, `registration.grant_generation`, and `peer.grants`.
It does not itself install receiver Authority. Choose only reviewed methods;
this command does not infer missing grants from an installation request.

## Suggested mechanism

1. Retain the reviewed registration outputs from the stopped-router registration
   procedure. Check their public pins against receiver configuration and retained
   device identity; assemble the explicit plan above. Keep all local runtime
   adapter/provider consent, native issuer, compiled pair and kill-switch pins.
2. Run the command shown above with the real private plan and a never-used output
   path. A complete database is staged privately using production Authority
   enrollment, scoped-grant and signed-delegation primitives. Publication is
   no-clobber. Failure before publication leaves no output database. Existing
   databases, symlinks and SQLite sidecars are rejected, not opened or repaired.
3. Success prints `runtime_authority_installed: true`, the exact public grant
   summary, and `receiver_started: false`. It does not start/stop processes,
   edit receiver configuration, connect to the network or install a guest.
4. During the existing owner-controlled receiver configuration/launch procedure,
   select that output as `authority_path`. The normal startup still checks the
   retained device key against `device`; runtime dispatch still intersects peer
   grants, exact scope, delegation, policy, issuer and native interlocks.
   A newly provisioned DB is not permission to repoint an existing receiver away
   from revoked state. Conflicting/revoked existing state requires its existing
   explicit operator revocation/reprovisioning procedure, not this bootstrap.

This is initial provisioning, not an update or merge command. A successful
retry refuses the existing output without changing it. If a process dies before
reporting success, retain the original output if present and inspect it rather
than deleting it. No running Authority is copied: the staging connection is
closed/checkpointed before publication. Existing runtime DBs and signed release
artifacts are untouched; only this new CLI entry point needs packaging for the
installation owner. Actual-host delivery and health remain that owner's work.

## Trusted-local retained expiry renewal

`Authority::renew_retained_receiver_in` is the separate Rust API for an already
installed receiver. It is not a wire operation, bootstrap, operator replacement,
or permission to infer renewal intent from a remote signature.

Required invariant: retain the exact hub/device/coglet binding, signed method
set, enrolled hub peer, and actor/ticket intersections. Explicit grant/scope
zero-expiry tombstones, ended tickets, missing rows/enrollment, and inactive
bindings fail closed. Ordinary positive expiry may have elapsed. No enrollment,
new method, new actor/ticket row, or operator reactivation is performed.

Suggested mechanism:

1. Under the owner's dispatch/configuration fence, open the existing Store's
   IMMEDIATE SQLite transaction. Retain the exact current signed delegation and
   exact grant/scope expiry and generation predecessors (not just an expired
   authorization result).
2. Using the existing retained guest key and `signing::preimage("delegation", ...)`,
   sign the same statement with only a greater absolute expiry and exactly-next
   delegation generation. Supply every signed method as a `RetainedGrant` with
   its exact `Grant` predecessor and at least one `RetainedScope` (exact `Scope`,
   expiry, generation). The receiver's grant peer must be the pinned hub.
3. Call `Authority::renew_retained_receiver_in(&mut tx, hub, device, hub, coglet,
   &expected, &signed, &grants, trusted_clock)`. Every renewed grant and scope
   advances its own generation by exactly one and adopts the signed expiry,
   which must exceed all supplied predecessors. Generations use checked addition;
   stale predecessors, overflow and unavailable/expired trusted time fail closed.
   Unselected actor/ticket rows remain unchanged.
4. Update the receiver's retained configuration/generation pins and receipt/audit
   in the same transaction, then commit before publishing live pins. The API
   uses a savepoint: an error rolls back its changes even if the outer caller
   catches the error and commits. Outer rollback also rolls renewal back. No
   independent Authority method or second Store is needed within the transaction.

`replace_delegation` remains an explicit operator-only replacement (including
reactivation); `rotate_delegation_in` remains bounded by the previous expiry.
Neither is automatic expiry renewal. The persisted SQLite integration tests in
`retained_renewal` cover reopen authorization and all-or-nothing refusal.

## Bounded verification

`cargo test --locked -p coglet-cli --test receiver` checks real subprocess
provisioning, durable exact actor/ticket/method/generation/expiry authorization,
valid retained proofs, wrong pins/signatures, non-private inputs, and no-clobber
state/sidecar refusal. The ordinary `operator` integration suite now provisions
its receiver through this CLI before real encrypted router-to-DeviceHandler
installation, start, status and stop. These tests use ephemeral keys only in
tests, not a production fixture issuer or live-host qualification.

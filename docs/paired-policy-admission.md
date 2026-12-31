# Atomic paired-policy admission and issuance recovery

This is a trusted-local operator API, not an ALPN method or public HTTP lookup.
It extends `local-1` additively. Older routers refuse the new operation names;
existing request/response envelopes and stored operation records are unchanged.
Implementation baseline: `6fd8457a6374561c051b03c6124a87a8143f30ac`.
Consumers must pin the merged revision containing this implementation, not just
this baseline or a successful qualification of an older router.

## Operations and schema

Use the existing length-prefixed JSON operator socket with OS peer credentials,
explicit UID/actor provisioning, and the existing `local-1` envelope:

```json
{
  "version": "local-1",
  "operation_id": "11111111111111111111111111111111",
  "op": "peer.policy.admit_pair",
  "timeout_ms": 5000,
  "params": {
    "policies": [
      {"peer": "<endpoint-id-1>", "role": "pod", "node_id": "runtime-one", "browser_allowed": false},
      {"peer": "<endpoint-id-2>", "role": "client", "node_id": "runtime-two", "browser_allowed": true}
    ]
  }
}
```

The example endpoint placeholders must be replaced with valid endpoint IDs.
The closed params object has exactly `policies`, an ordered array of exactly two
closed policy objects. Each has exactly `peer`, `role`, `node_id`,
`browser_allowed`, using `peer.policy.set` validation, except role and node ID
must be non-null and the peers must be distinct (including alternate encodings
of the same endpoint). Role is `pod`, `client` or `hub`; node ID follows the
existing `device-node-id` rule. All four policy fields are immutable after
successful paired admission.

The caller generates and retains a stable `operation_id` **before sending**.
It is the issuance ID, scoped by authenticated OS UID. The durable identity is
the entire canonical request excluding only `timeout_ms`, including array order,
version and operation. A retry with changed payload is `conflict`, even after
restart. Do not allocate a new ID to resolve a missing reply.

`peer.policy.admit_pair` must be explicitly present in provisioning operations;
its authority is the same trusted-local policy authority as `peer.policy.set`,
not invitation/grant authority. Under one SQLite IMMEDIATE transaction, it
refuses if either peer exists in `peer_policies`, `devices` or `revoked_peers`,
including policy-only entries invisible to `device.list`. Otherwise both exact
policies and permanent pins commit with the terminal receipt and audit. There
is no partial success. `device.list` remains a list of registered runtimes, not
a policy-absence check. Admission itself enrolls nobody and creates no grants.

The existing policy writer uses an IMMEDIATE transaction too. If it wins first,
admission refuses without changing either policy. If admission wins first,
policy.set refuses any changed pinned policy (`conflict` in the kernel API;
legacy socket setter retains its existing failed/invalid_argument envelope).
An exact policy.set is harmless. Database update/delete guards retain the same
immutability even when a previous router binary opens the database. Revocation
still fences enrollment and dispatch; it does not free a pinned identity for
rebinding. There is deliberately no unpin/rebind operation.

Success is the standard durable `applied` receipt with a sequence step and null
result. Existing-binding refusal is a durable `failed` receipt with `conflict`
and null result. Invalid schema is rejected before admission. Authorization
failure is `permission_denied`. Storage failure after durable admission returns
`queued`, not failed or applied; no committed terminal outcome is asserted.
The existing bounded operation journal limits remain 4096 permanent IDs and
64 MiB; exhaustion refuses admission, never evicts reconciliation records.

## Read-only reconciliation

Explicitly provision `issuance.get` in addition to the original operation:

```json
{
  "version": "local-1",
  "operation_id": "22222222222222222222222222222222",
  "op": "issuance.get",
  "timeout_ms": 5000,
  "params": {"operation_id": "11111111111111111111111111111111"}
}
```

Lookup returns the **original** `local-1` response (original ID and operation),
not a receipt for the read. It allocates nothing and causes no retry/effect.
It supports only paired admission, `enrollment.window` and `enrollment.invite`.
It requires the same authenticated UID, explicit lookup permission, and fresh
permission for the original retained request, including invite peer/grant
ceilings. Unknown IDs, another UID, and no longer authorized originals are
indistinguishably denied. Only receipt/result are returned; retained intent,
invite hash and invitation secret are never disclosed. No remote/public lookup
is registered. Existing invite provisioning receives only a caller-generated
secret hash; the secret remains with the caller and is never recoverable here.

## Partial and uncertain issuance

Policy admission, enrollment window and each invite are separate transactions,
not a distributed all-or-nothing enrollment ceremony. Track a stable ID and
exact request for **each** operation, and retain the invitation secrets securely
before sending their hashes. Existing `enrollment.window` and
`enrollment.invite` already use the same durable operation journal. Lookup now
makes those receipts readable without resubmitting effects.

- Lost reply before admission: lookup denies (also indistinguishable from lack
  of authority); identical retry may admit the original request.
- `queued`: admission is durable but effect/outcome is not terminal. Read-only
  lookup does not execute it. Identical retry resumes using the same ID;
  storage/audit failures roll back both policies or the entire invite effect.
- Lost reply after terminal commit: lookup or identical retry returns the
  original outcome without inserting policies, opening a window or issuing
  another invitation.
- One invite applied and another queued/failed: report partial issuance; do not
  infer enrollment, retry with a new ID, undo policy pins, or widen grants.
  Reconcile each original ID separately. A semantic failed receipt is terminal.
- A historical applied window/invite receipt proves the original commit, **not**
  current validity, enrollment, connection, ownership or usable authority.
  Windows remain process-local and close on restart; TTL, consumption,
  revocation and grant expiry still apply. An identical retry never rearms a
  window or invite. If a fresh window/invite is really required after expiry or
  restart, that is a separate explicitly authorized issuance with fresh IDs and
  secret, not automatic lost-reply recovery. Never silently mint replacement
  authority or claim success from policy admission alone.

## Migration, rollback and qualification boundary

Kernel startup adds `paired_policy_pins` and two guards on `peer_policies` using
`IF NOT EXISTS`; no existing policy or operation record is rewritten. Existing
operator records retain their FULL/WAL durability. No secrets or new authority
are copied during migration. Back up the state directory by the existing
operator procedure before upgrade; this change performs no deployment.

An older binary can read old tables and operation records and can continue
unrelated operations; it cannot execute new operation names. Keep the new table
and guards on rollback: dropping guards would permit rebinding and is not a safe
rollback. Legacy attempts to change a pinned policy fail closed. If restoring
a pre-upgrade database, independently retire any issued authority first;
restoring old data cannot be used as issuance reconciliation. No live restore,
cleanup, migration execution or deployment is authorized by this document.

Local tests cover transactional rollback, policy-only refusals, competing
admissions, legacy setter contention, same-ID retry/mismatch, queued and terminal
restart recovery, invitation partial/uncertain outcomes, and unauthorized or
secret-disclosing lookup negatives. These do not qualify a deployed binary,
real enrollment, devices, transport availability, or existing-runtime ownership
setup. Deploy qualification must separately pin the merged binary/schema and
exercise authorized end-to-end enrollment and expiry/revocation behavior.

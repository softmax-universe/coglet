# ADR-0054: Dynamic coglet provisioning (`hub.provision`, Router 2.3)

- Status: Proposed
- Date: 2026-12-20
- Authors: Coglet dynamic-provisioning slice 1
- Supersedes / superseded by: Supplements ADR-0004 (hub protocol) and ADR-0018 (local operator control); leaves existing 2.0/2.1/2.2 methods and static `targets` unchanged

## Context

Previously, adding a brand-new coglet identity to a running deployment required
stopping both `coglet-hub` (offline `register-coglet` under `StateLock`) and
`cogletd` (editing `CONFIG.json` `targets`, pre-provisioning `authority_path`,
and restarting the daemon). While updating code on an already-registered coglet
works live via `manage.patch`, creating and starting a new coglet on demand
(for example, a Factory-built helper coglet requested by an existing coglet)
could not happen without restarting both daemons.

Dynamic provisioning must preserve Coglet's core trust boundaries:
- Private keys never cross the wire; a coglet cannot self-authorize its own
  creation or escalate privileges.
- Both the router (`coglet-hub`) and device (`cogletd`) enforce independent,
  opt-in operator-pinned ceilings (`SpawnPolicy` on the hub,
  `DynamicTargetPolicy` on `cogletd`). Absent either opt-in, dynamic
  provisioning fails closed (`permission_denied`).
- Restart recovery on `cogletd` re-validates persisted dynamic targets against
  the current local `DynamicTargetPolicy`; narrowing or removing the policy
  fences previously provisioned dynamic targets on boot.

## Decision

### 1. Router 2.3 wire method `hub.provision`

Add `hub.provision` to Router 2.3 (negotiated via `hub.enroll` offering
`["2.3", "2.2", "2.1", "2.0"]`; refused with `unsupported_version` on 2.0/2.1/2.2
sessions):

- **Direction:** router → device (`Role::Hub` → `Role::Device`).
- **Target:** `coglet-id` (the new coglet ID `coglet:<pubkey>`).
- **Context:** required `hub-context` (`{actor, ? ticket}`).
- **Params (`hub-provision-params`):**
  - `delegation`: coglet-key-signed `hub-signed-delegation` binding
    `(hub, device, coglet, generation, expires, methods)`. `hub.provision` MUST
    NOT appear in `delegation.statement.methods`.
  - `grant_generation`: positive `uint64` (`>= 1`) for the target's grants.
  - `operations`: bounded array (`<= 64`) of requested `capability-name`
    operation grants for the coglet.
  - `resources`: bounded array (`<= 32`) of requested `capability-name`
    exclusive resource grants for the coglet.
  - `approval` (optional `hub-provision-approval`): `{signer, expires, digest,
    signature}` signed with Ed25519 over domain-separated preimage
    `"coglet/hub/0:provision-approval\n" || cbor({hub, device, coglet,
    grant_generation, delegation_generation, operations, resources, expires})`.
- **Result:** `hub-mutation-receipt` (`applied` on success; idempotent on exact
  `(operation_id, target, intent, scope)` retry; `conflict` on changed intent,
  conflicting target, or collision with a static target).

### 2. Device-side `DynamicTargetPolicy` and auto-admit vs. approval gate

`cogletd` accepts `hub.provision` only when `DeviceConfig.dynamic_targets` is
explicitly configured and the hub holds an active connection-scoped
`(hub, "hub.provision", null)` grant plus matching `(hub, actor, ticket,
"hub.provision", null)` scope at or above `provision_grant_generation`:

- **Auto-admit within ceilings:** when `require_approval` is `false`,
  `operations` are a subset of `allowed_operations` (and contain no private
  namespace such as `speech.*`, `mail.*`, `health.*`, `location.*`, `person.*`,
  `media.*`, `people.*`, `messaging.*`), `resources` are a subset of
  `allowed_resources`, `delegation.statement.methods` are a subset of
  `allowed_methods`, and the dynamic target quota (`max_targets`, bounded
  `1..=64`) is not exceeded, `cogletd` admits the target without `approval`.
- **Approval outside auto-admit ceilings:** if `require_approval` is `true` or
  any requested operation/resource falls outside the auto-admit lists, every
  extra entry must be covered by `approved_operations` / `approved_resources`
  and `params.approval` must carry a valid, unexpired Ed25519 signature from
  the operator-pinned `approval_signer` over the exact request binding. Missing
  `approval_signer` or invalid/expired proof fails closed (`permission_denied`).
- **Atomic durable commit:** inside one `IMMEDIATE` SQLite transaction on
  `authority_path`, `cogletd` records the target pin, grants, delegation,
  per-target `proto_grants`/`proto_scopes` (capped by `delegation.expires`),
  and the `applied` receipt, then activates the target live in `DeviceHandler`
  so `manage.patch` → `hub.install` → `hub.start` can execute immediately
  without restarting `cogletd`.

### 3. Hub-side live `coglet.register` and `coglet.provision` (`operator.sock`)

Extend the local `local-1` operator socket with two opt-in operations gated by
`Provisioning.dynamic_spawns` (`SpawnPolicy`):

- `coglet.register`: atomically registers the new coglet in `registry` and
  `proto_delegations`, installs the device's per-target `proto_grants` bounded
  by `SpawnPolicy`, and retains the dynamic spawn spec (`operations`,
  `resources`, optional `approval`) without stopping `coglet-hub`.
- `coglet.provision`: durable saga operation that dispatches `hub.provision`
  over the device's live Router 2.3 session with original-ID `hub.receipt`
  reconciliation.

## Alternatives

- **Local-only `cogletd` admin socket:** avoids a Router protocol minor version
  bump, but only works when `coglet-hub` and `cogletd` share one host and
  cannot provision remote devices over iroh.
- **Allowing `hub.install` to auto-create unpinned targets:** conflates code
  installation with authority creation and removes the explicit device-side
  ceiling/quota/approval gate.

## Consequences

- **Additive:** Router 2.0/2.1/2.2 peers continue unchanged; `hub.provision`
  fails with `unsupported_version` unless 2.3 is negotiated.
- **Fail-closed default:** deployments without `dynamic_spawns` on `coglet-hub`
  and `dynamic_targets` on `cogletd` refuse all dynamic provisioning.
- **Scope boundary (slice 1 vs. slice 2):** this ADR and slice 1 deliver the
  live hub + `cogletd` hot-load control plane. Slice 2 connects Factory guest
  spawn proposals and the host Builder/Provisioner loop to these live APIs.

## Verification

- Spec fixtures and negative vectors in `spec/fixtures/hub/cases.json` plus
  `codegen/run --check`.
- `coglet-proto` unit tests for Router 2.3 negotiation, `hub.provision`
  direction/version enforcement, and atomic `Authority` dynamic target storage.
- `coglet-runtime` and `coglet-hub` real-iroh integration tests covering:
  live `coglet.register` → `coglet.provision` → `manage.patch` → `hub.install`
  → `hub.start` (real WAMR) on running daemons without restart, auto-admit vs.
  approval-gated ceilings, quota/private-op/bad-approval/revoked-grant refusals,
  idempotent retry, and `cogletd` restart recovery plus narrowed-ceiling fencing.

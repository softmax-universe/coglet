# Initial private-store ingress

The product seam for M5-PRIVATE-INTEGRATION-v1 is the existing adapter receiver,
not `manage.write`, initial `/data` files, or data disguised as `/code`.
`mail.*`, `health.*`, `location.*`, and `person.*` event kinds are private in
addition to (not aliases of) `speech.*`.

## Trusted setup and input

1. The authenticated local operator pins the actual adapter source and sole
   permitted target with `SurfaceBinding`, and approves the exact schemas and
   event kinds using `TrustedExtensionCatalog::from_pinned_bytes` (compose
   multiple catalogs with `TrustedExtensionCatalog::compose`). Peer-advertised
   schemas or an asserted owner field confer no authority.
2. Install the target and call the existing trusted-local library API
   `DeviceHandler::provision_private_owner(target, source, kinds, actors)`.
   This retains an absent-only initial owner at epoch one in that target's WAL.
   Source syntax remains `surface:<64 lowercase hex>`; the target's manifest ID
   supplies the owner. Kinds are sorted, unique exact names, not wildcards.
   Existing/fenced/revoked bindings cannot be overwritten. Actor export grants
   are independent of adapter leases and can be bound separately.
3. Use `SurfaceSession::with_service` over the supported authenticated adapter
   link. The existing receiver validates the negotiated catalog, source binding,
   current adapter grant epoch, event lease, schema and bounds. Admission at
   `RuntimeService::record_surface_event` additionally requires the exact current
   unfenced private owner kind. It captures source, manifest owner, ownership
   epoch and kind in `EventLease::provenance`, atomically with the event and
   source highwater in the existing WAL. An adapter grant epoch is not an
   ownership epoch. Generic `RuntimeService::enqueue` refuses store namespaces,
   even without a provisioned catalog. Feature-off builds refuse store ingress.

## Runtime database and derived outputs

Use the existing authenticated scheduler library seam
`RuntimeService::run_next_database(context, DatabaseStep { ... })`, with its
existing `Deployment`/`Catalog`/`Database` identity, code, schema, grants and budget
checks. The guest consumes the admitted event and uses the normal typed DB
import. `Unit::complete` publishes through `WalJournal` into the same runtime WAL;
`recover_database` reconciles the original decision without running the guest.
No new database, RPC, daemon database-admission profile or migration authority is
introduced here. The stock daemon's unsupported DB deployment remains refused.

`private_step_note` accumulates the lease's admission-time provenance with all
prior dependencies. That same candidate is retained by ordinary and database
step completion/recovery. The existing receiver gates step/log/status/receipt
and exact guest-derived files against these dependencies and current actor,
owner, source epoch and export revision. A later public/timer turn does not
clear a private dependency. Unknown external boundary/file inputs still taint
the whole result; this seam does not bless arbitrary imported DBs or files.
The product's schema migration and authenticated scheduler provisioning remain
separate obligations: begin with the operator-approved DB and admit private
records through this event path, never a bulk plaintext initial-file bypass.

## Limits

This is initial-owner ingress, not a new store transfer protocol. Existing signed
ADR-0038 transfer artifacts remain speech-only, with unchanged speech semantics.
Do not transfer/rebind store ownership by deleting/reprovisioning a WAL. Unknown,
legacy or mixed custody refuses export. The existing publication fences and
method/peer/actor/ticket/path authority still apply; this is not bulk export or
shared-memory retention permission. Products retain private data on the mini.
Synthetic tests exercise real event admission, real Wasm/SQLite/WAL commit and
reopen plus receiver classification. They do not activate a product deployment,
perform a live migration, or prove installed mini backup/residency/cutover.

# Initial private-store ingress

The product seam for M5-PRIVATE-INTEGRATION-v1 is the existing adapter receiver,
not `manage.write`, initial `/data` files, or data disguised as `/code`.
`mail.*`, `health.*`, `location.*`, `person.*`, `media.*`, `people.*`, and
`messaging.*` event kinds are private in addition to (not aliases of) `speech.*`.
The [BB people/messaging catalogs](../../spec/products/babybear/README.md) pin
the frozen M5.2 payload mapping; `people.*` is distinct from the `person.*`
private store. Phone chat uses the frozen messaging network enum, not speech.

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
   even without a provisioned catalog. `hub.inbox` also refuses these event kinds;
   it cannot manufacture surface provenance. Feature-off builds refuse store ingress.

## Runtime database and derived outputs

Use the existing authenticated scheduler library seam
`RuntimeService::run_next_database(context, DatabaseStep { ... })`, with its
existing `Deployment`/`Catalog`/`Database` identity, code, schema, grants and budget
checks. The guest consumes the admitted event and uses the normal typed DB
import. `Unit::complete` publishes through `WalJournal` into the same runtime WAL;
`recover_database` reconciles the original decision without running the guest.
No new database, RPC, daemon database-admission profile or migration authority is
introduced here. The stock daemon's unsupported DB deployment remains refused.

For an explicitly embedded receiver, the authenticated local operator may supply
`ReceiverDatabase::new(engine, code, manifest, pins, original_db, catalog)` to
`DeviceHandler::new_with_databases` before serving. This finite, exact-target
library composition admits signed DB installs and runs queued `manage.step`
through the same `DatabaseStep` path. A prior real `manage.pause` is required.
It preserves the original receiver operation, actor, optional ticket and audit;
`receiver_finish_step` and private completion are part of the same prepared
DB/WAL decision, not synthesized after commit. There is no remote registration,
serialized startup option, automatic DB creation, free-running scheduler or new
owner authority. All stock constructors and generic manifest admission retain
the ABI 1.1 refusal. Native and private foundation features remain explicit.

The collaborator serializes its bounded synchronous guest with the existing
Authority writer, receiver drain permit, coordinator and original DB. It checks
current original-method authority and the kill switch before preparation and
again at the durable entry fence after engine admission; publication/recovery
also rechecks. It never holds these locks across network waits. A separately
bound entry-authority provider or ordinary native scheduler is incompatible and
refuses, rather than being temporarily disabled. Reopen must supply the original
DB and the same approved code/schema/catalog pins. Marker-present recovery
publishes the exact prepared completion without guest execution; held or
unprepared unknown attempts stay fenced. Historical receipts still require the
existing current private export and per-poll transport authorization.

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

For an existing deployment use `RuntimeService::open_database(root)`: it opens
only an existing DB (no SQLite CREATE or host-table initialization), then checks
every committed database decision in the original cumulative WAL, including prior
segments, against its transactional DB marker. `verify_database` returns typed
`coglet_db::ContinuityError::{Unavailable,Mismatch}`; `run_next_database` and
`recover_database` repeat the check before guest entry or recovery, converting
that refusal to their existing string-error API. Schema/owner/catalog equality
is not origin evidence. Initial creation/migration remains explicitly caller-owned.

Compatibility needs no migration or new first-bind token: each existing successful
`Unit::complete` already atomically wrote its exact step/hash/catalog/revision
marker with the DB transaction. Existing pairs verify those original witnesses;
missing markers are never synthesized or rebound. Before the first published DB
decision there is no WAL-backed witness: the operator must select the original
approved DB, including its pending preparations. This is not a certificate against
dispatcher-only rollback, a copied DB retaining every witnessed decision, or loss
of a first committed-but-unpublished decision. Those cases still require the
original DB and aligned backup/reconciliation discipline of ADR-0013. Direct
`Database::open` remains an explicit provisioning API, not a safe restart opener.
No DB is opened by ordinary runtime WAL open, replay, or the stock daemon.

## Limits

The media consumer uses exact `media.intent` / `media.snapshot` kinds and its own
closed, digest-pinned payload catalog. The tests here use a synthetic closed
`{value: tstr}` schema, NOT the product media schema. Payload owner/epoch fields
are not authority. The legacy Babybear `babybear.media_intent` synthetic route
is public only and supplies no private provenance; products must separately
qualify the `media.*` ingress and guest composition. No feature or deployment
is enabled by adding this reservation. Both runtime and receiver foundation
features remain opt-in; native execution additionally needs `native-engine`.

This is initial-owner ingress, not a new store transfer protocol. Existing signed
ADR-0038 transfer artifacts remain speech-only, with unchanged speech semantics.
Do not transfer/rebind store ownership by deleting/reprovisioning a WAL. Unknown,
legacy or mixed custody refuses export. The existing publication fences and
method/peer/actor/ticket/path authority still apply; this is not bulk export or
shared-memory retention permission. Products retain private data on the mini.
Synthetic tests exercise real event admission, real Wasm/SQLite/WAL commit and
reopen plus receiver classification. They do not activate a product deployment,
perform a live migration, or prove installed mini backup/residency/cutover.

## Named media qualification matrix

These tests cover both exact media kinds as well as the four existing store
kinds. They are implementation tests of the existing pinned in-process receiver,
not a new frozen wire corpus or product deployment gate.

| Requirement | Named test | Applicability |
| --- | --- | --- |
| No catalog/generic enqueue cannot fall back public | `private_store_ingress_never_uses_generic_enqueue` | default and foundation |
| No private-kind `hub.inbox` admission or receipt | `media_private_hub_inbox_cannot_supply_surface_provenance` | default and foundation |
| Feature off refuses negotiated exact kinds | `private_store_feature_off_refuses_instead_of_public_fallback` | default only; feature-on counterpart below |
| Owner positive; absent/observer/wrong kind; atomic provenance/highwater; cumulative output/read authority and actor revoke | `private_store_exact_owner_admission_and_cumulative_derived_exports` | foundation |
| Wrong source/target/kind, closed schema, stale adapter, expired/revoked grant | `media_private_receiver_rejects_wrong_source_target_schema_and_adapter_authority` | foundation |
| Original-WAL corrupt/foreign/reseeded metadata refusal, missing lease provenance purge | `media_private_original_wal_reopen_refuses_foreign_or_reseeded_provenance` | foundation |
| Initial imports stay unavailable | `private_store_unknown_file_origin_stays_tainted_and_unexportable` | foundation |
| Legacy public/unleased entries purged; current ownership epoch required | `private_store_unleased_legacy_events_are_never_deliverable`, `private_store_lease_delivery_and_recovered_metadata_require_exact_current_binding` | default / foundation, and foundation respectively |
| Compiled Wasm consumes actual event, typed SQL readback, cumulative ordinary next turn, original-WAL recovery/no repeat | `private_store_native_database_admission_readback_and_wal_provenance` | foundation + native-engine |
| Original WAL refuses missing/empty/foreign/stale DB, no guest/creation; original pair and immutable enqueue dedup survive | `mock_original_wal_database_continuity`, `real_wamr_original_wal_database_continuity` | native-engine; existing-library DB seam, synthetic data |
| Prepared step provenance persists without restoring pre-revocation authority; identical publication is idempotent | `committed_private_provenance_survives_without_restoring_prepared_authority` | foundation + native-engine; journal metadata unit control |
| Public DeviceHandler exact-kind provision/retry, restart, actor unbind/final permit fence | `media_initial_owner_public_api_exact_retry_restart_and_actor_fence` | foundation (enables `device`) |

The native DB fixture compiles bounded WAT and executes WAMR, with nonzero
measured compute; it is not the Babybear guest, provider/device execution or an
installed daemon pilot. Reopen tests retire and open the same original WAL;
DeviceHandler restart is a library host restart, not a claimed SIGKILL test.
Existing private receiver/publication/FIN suites remain required regression
gates. They are not rebranded as all-export M5 media integration. The consuming
product owns schemas, guest composition, import/parity and installed cutover.

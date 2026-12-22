# Trusted local extension catalogs (ADR-0017 prerequisite)

This is supervisor provisioning, **not a wire message, guest import, grant source,
or production game registration**. Built-in bindings remain unchanged. A default
`RuntimeService::open` or `SurfaceSession::new` has no extensions. The embedded
C ABI can opt in through trusted start configuration (ADR-0022), as below.
Linux pointer/socket tests do not qualify Apple sandbox/device execution,
native game producers, motor/research effects or SDKs.

## Exact consumer API

```rust,ignore
let catalog = coglet_runtime::TrustedExtensionCatalog::from_pinned_bytes(
    &std::fs::read("catalog.json")?,
    "<64 lowercase hex SHA-256 of EXACT file bytes>",
)?;
let service = coglet_runtime::RuntimeService::open_with_catalog(
    wal_path, &setup, 128, catalog,
)?;
// Attach service to SurfaceSession::with_service or SurfaceListener::with_service.
```

Production daemon (the existing arguments retain their meaning):

```sh
cogletd --surface-service-socket SOCKET BINDING_JSON UID WAL SETUP_JSON \
  --trusted-extension-catalog CATALOG_JSON SHA256
```

Managed router daemon (`--router-service`): each local `targets[COGLET_ID]`
record selects `contract_profile` independently of the optional
`"trusted_extension_catalog":{"json":"<exact reviewed catalog JSON text>","sha256":"<64 lowercase hex SHA-256>"}`.
The profile defaults to `surface-0.1` and is used to construct setups from
signed patches during both installation and code-history authentication.
The closed catalog record supplies reviewed schema bytes. The top-level
`catalog` only advertises capabilities. Invalid local artifacts fail before
daemon recovery tasks or listeners. Install and recovery load the exact pinned
bytes under the target's profile and require the installed setup to agree.
The adapter listener shares that managed runtime service.
For explicit multi-artifact managed targets, the same catalog record may include
`additional: [{json, sha256}, ...]` with at most seven additional artifacts (eight
in total). This is a flat list: nested `additional` records are refused. Each
artifact is independently digest/profile validated, then the existing
`TrustedExtensionCatalog::compose` rejects all operation/schema/resource
collisions and retains each individual operation's exact pin. Empty/omitted
`additional` preserves the original single-artifact pin and behavior. This only
provisions schemas; it grants no assignment, browser operation, private transport,
provider disclosure, publisher trust or native enrollment. In particular browser
work needs the independently pinned intent and browser artifacts; default
speech-only targets are not changed.
The existing WAL catalog/profile pin refuses recovery with omitted or different
catalog bytes; whitespace-only changes require a new WAL too. Omission preserves
built-ins-only behavior. No remote install request can provision this authority.

Embedded C ABI start (after the unchanged immutable `coglet_runtime_configure`):

```json
{"wal":"/absolute/product/state.wal","setup":{},"trusted_extension_catalog":{"json":"<exact reviewed catalog JSON text>","sha256":"<separately pinned lowercase SHA-256>"}}
```

`setup` above is a placeholder for the normal complete runtime setup, not an
executable example. ADR-0030 adds explicit trusted local naming selection:
`setup.contract_profile` is `surface-0.1` (omitted default) or `surface-0.2`.
The embedded loader uses that selector before catalog admission. The daemon
accepts `--contract-profile surface-0.2` in service-socket mode and injects the
same trusted setup field; omission selects `surface-0.1`, and any explicit setup
selector must agree with the daemon selector. Unknown, malformed or duplicate
selectors are refused before listening. The profile is not a catalog field or
manifest format version. Catalog-free startup persists it too; recovery fences
both the catalog digest and profile. A service provisioned with `surface-0.2`
now selects wire `0.2` when offered, using its generated version-specific rules.
Otherwise it selects `0.1`; a local `surface-0.2` service withholds all product
extensions (including two-component product names and empty entries/resources)
on that downgraded connection while preserving built-in Face/speech. The stored
catalog/profile pair and pending extension receipts are not rewritten. Retained
extension retries remain unavailable until a suitable `0.2` connection. Existing
`surface-0.1` provisioning retains its two-component trusted-extension behavior.
Wire transport tests use a synthetic closed catalog; they do **not** qualify the
Softmax app catalog, Swift SDK, native app controls or actual UI coverage.

The optional catalog must be a closed JSON object with both
string members; arrays, unknown fields and missing members return -1. Invalid
catalog/pin or WAL pin mismatch returns -2 without publishing a service (status
remains 1). The outer config is bounded to 16 MiB; decoded `json` bytes to 1 MiB.
The digest covers decoded UTF-8 bytes, not the JSON string's escaping. Omitted
(or null) provisioning preserves built-ins-only startup; the immutable binding
is never changed. Close every live link before stop; a new identity still needs
a new process. Ordinary startup refusal does not prohibit negotiation-only open.
Both default and native-engine builds validate provisioning identically; only
native-engine executes Wasm. No headers or C signatures change.

A missing file/pin, invalid pin, unknown option or digest mismatch fails before
listening. The exact digest is stored with the WAL; reopening requires the same
catalog bytes/pin. Removing/changing the catalog is not a way to reinterpret
historical receipts. Rollback disables new provisioning; an existing catalog WAL
requires its original configuration for audit. No process-global registration and
no network schema lookup occur.

The small [example](examples/trusted-extension-catalog.json) is deliberately a
**synthetic fixture**, not a complete game/1 catalog. Its exact file pin is:

```
2f3ab80d5b09134e35a2e63e5a3c14e314e61ac12135fa0a1c723aaf02cf79dd
```

Pin reviewed distribution bytes; do not compute a new pin from an untrusted file
at deployment and call that trust. Whitespace changes also change the pin.

## Local artifact v1

Top-level fields (unknown fields rejected):

- `version`: exactly 1; `namespace`: one capability component, excluding built-in,
  reserved and illustrative fixture namespaces.
- `entries`: entry name -> array of allowed exclusive resource names. Entries,
  operations and resources stay in this namespace.
- `schemas`: explicit HTTPS URI -> rule name in `rules`. URIs outside the frozen
  `coglet.dev/spec/messages/` namespace refer to **embedded local IR**, not URLs to
  fetch. Missing rules/URIs fail startup.
- `rules`: generated CDDL IR dictionary, shared in shape with Java
  `Codec.validateWith` and Rust `coglet_types::validate_with_schema`.
- `operations`: operation name -> closed record `{entry, direction, input,
  output?, resources, single_owner, selection?}`. Direction is `event`, `read` or
  `action`. `input`/`output` are keys in `schemas`. Read/action require output;
  events forbid it. `single_owner` must be true. Each required resource must be
  declared on the exact entry, and must also be present in the owner's grant.

Capabilities advertise input URI for events/actions and output URI for reads.
Both directions still validate. One binding grants no sibling operation authority.
Built-in operation/schema overrides are refused. Resource declarations are trusted
policy, not inferred product rules: product owners must pin the reviewed complete
operation/resource table (the example exercises control, overlay and helper).

Supported finite IR forms, with exact keys:

| Opcode | Fields besides `op` |
|---|---|
| `ref` | `name` (local existing rule, no recursive references) |
| `record` | `fields`: array of exact `{name,optional,type}` records, no rest |
| `union`, `intersection` | nonempty `items` array |
| `array` | integer `min`, `max` (0 <= min <= max <= 262144), `item` |
| `primitive` | `name`: `tstr`, `bool`, `null` |
| `range`, `size` | integer `min`, `max` |
| `literal` | profile-valued `value` |
| `regexp` | `pattern` string using the common generated validator semantics |

Unknown opcodes/keys, unresolved references, open maps, unbounded arrays and
recursive rules are refused, including unused rules. Whole artifact <= 1 MiB;
IR nesting <= 64. All payloads retain the common CBOR profile and transport limits;
extension event payloads also have a 262144 encoded-byte ceiling. A structurally
valid but unsatisfiable range/regexp is not a useful product contract; product
schemas still need their positive/negative fixture suite.

`selection` is event-only and exactly `{operation_field,args_field,value_field,
reads:[operation names]}`. Field names are distinct. Reads must be configured read
operations. `game.observation` requires selection: it validates selected read args
AND output (not a union sibling), then requires the current event grant AND the
selected read grant of the single supervisor-bound owner. Observation grant_epoch
must match. No surface read reply becomes an event.

## Trusted local one-shot read plan

Optional `SETUP_JSON.supervisor_reads` is an array (maximum 16) of closed records:

```json
[{"surface":"surface:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
  "coglet":"coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  "operation":"game.state","args":{},
  "correlation_id":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","timeout_us":1000000}]
```

This is a product-neutral supervisor sampling seam, not observation-query
registration or a guest-controlled request. It requires the runtime's exact
manifest owner, distinct valid correlation IDs, selected read input schema and
0 < timeout_us <= 60000000. The existing private socket/embedded pump waits for
matching authenticated surface and current operation/resource/owner grants.
Original operation/args/correlation are persisted at service creation and attempt
reservation commits before transport exposure. Valid results are retained in
`supervisor_reads` WAL audit under that original binding; no inbox/wake/event is
created. In-memory trusted callers still use `request_read`/`take_read_result`.
Audit is not guest-readable authority and is not an automatic event producer.

The plan is immutable for this WAL. Each entry is attempted once; interrupted,
expired or disconnected reads remain without a response, and are **not resampled**
on reconnect/reopen. To request another sample use a new supervisor lifecycle,
not reuse of a correlation or silent reset. Queued results remain owner-scoped and
revocation-purged through the existing native read lifecycle.

## Same-runtime catalog composition

`TrustedExtensionCatalog::compose(Vec<TrustedExtensionCatalog>)` composes
individually pinned, validated local units; the daemon accepts repeated
`--trusted-extension-catalog CATALOG_JSON SHA256` arguments. All units MUST use
one contract profile. Empty sets, fixture catalogs, duplicate entries,
operations, exclusive resources and schema URIs MUST be rejected, even when
colliding definitions are identical. Disjoint units MAY share a namespace;
namespace equality alone grants no operation, resource or read-result authority.
Rule names remain artifact-local and MUST NOT be merged into a global rule map.
Selected-read bindings still resolve only within their original artifact.

Canonical unit order is `(namespace, exact-byte SHA-256)` lexicographic order.
One unit retains its original pin. Multiple units use SHA-256 of UTF-8
`coglet-catalog-set-v1:` followed by their ordered pins joined by commas. This
preserves existing distinct-namespace composite identities, makes same-namespace
order irrelevant and fences removal/addition/changed bytes across WAL recovery.
Passing an already composed set is equivalent to passing its individual units;
repeating a unit is a collision, not an idempotent new authority grant.

This is trusted startup provisioning only. It neither dynamically installs a
coglet nor changes the daemon's target/lifecycle authorization. Multiple managed
coglets keep their existing per-target services and single supervisor policy;
composition does not make one coglet another's private owner.

## Trusted-host direct delivery (`RuntimeService` hosted API)

A hosted supervisor that owns the `RuntimeService` in-process may drive it
without a `SurfaceSession`: `deliver_event`, `step_hosted`, `take_dispatches`
and `deliver_outcome`. This is **not** a new authority and changes no wire or
ABI contract. The pinned `TrustedExtensionCatalog` stays the only admission
policy:

- `deliver_event` admits only a catalog `event` operation of the service's
  catalog, subscribed by the manifest, whose `source` is the derived hosted
  identity (`surface:` + SHA-256 of `coglet-hosted-surface-v1:<coglet>`), with a
  schema-valid payload (and valid selected read for `game.observation`-style
  bindings). Built-ins, `runtime.*`, `action.outcome`, `llm.reply` and the
  private-store namespaces are refused. Source `seq`/`logical_time` are
  monotonic exactly as on the surface path.
- `step_hosted` refuses every grant that is not one of the manifest's
  `required_capabilities` (so it never widens: a catalog operation the manifest
  did not require, a `runtime.*`/`action.outcome`/`llm.reply` name or a
  private-store kind is refused), refuses calibrated Work that needs joined
  native execution, and refuses a router batch containing a non-catalog event
  before any guest entry, then runs the ordinary durable `run_next`.
  `take_dispatches` and `deliver_outcome` apply the same lifecycle gates
  (running, no pending code application, no unresolved attempt, no unjoined
  Work) and never touch an action ID reserved by the router receiver.
  `take_dispatches` does not refuse a paused runtime (already-committed
  actions are still persisted and returned); the other three do. Dispatch
  `prepared_at` and outcome time are clamped to the runtime's logical time.
  `deliver_outcome` shares the hosted source's `seq` high-water mark with
  `deliver_event`, so hosts must use event `seq` values above any
  outcome-consumed value.
- `take_dispatches` persists each catalog `action` dispatch before returning
  it. A committed action that is not a catalog action, whose args fail the
  pinned input schema, or whose deadline has passed is rejected back to the
  guest (`runtime.action_rejected`), never executed or dropped silently. No
  dispatch is returned twice.
- `deliver_outcome` accepts a terminal only for a retained hosted dispatch and
  validates a success result against the catalog output schema; an identical
  retry is a no-op and a differing second outcome is a conflict.

The hosted surface identity is derived and enforced: `SurfaceBinding::new`
(and so `from_config`) refuses a binding whose surface id equals the hosted
identity of any permitted coglet, so adapter sessions can never alias it.
Hosted dispatch envelopes are synthetic: `accept` is recorded as accepted and
`grant_epoch` is the constant 1, because no adapter admission or grant exists
on this path (the trusted host performing the action is the admission).
Hosted events are limited to 262144 encoded payload bytes for every kind,
`payload.text` is limited to 16384 UTF-8 bytes as on the surface path, and a
`game.observation` `grant_epoch` is not checked on this path. There is no
`session.authorize` equivalent: a trusted host is trusted for selected reads,
and the pinned catalog binding (supported read, args and value schemas) alone
decides admissibility. Private (`speech.*` and private-store) kinds are
refused outright.

A crash between a dispatch's WAL commit and the host receiving it never
redispatches: the dispatch is retained and the host reconciles by id with
`deliver_outcome`. A crash before the commit leaves the action pending, so the
next `take_dispatches` returns it once.

### Checkpoints

`checkpoint(change)` returns a setup that continues the service in a new, empty
journal. It changes nothing in the old one. The host stores the setup, opens it
at an empty path and passes the same setup on every later open, as it does with
an ordinary first setup. Keep the old journal until the first open has succeeded;
if that open fails or the process dies during it, delete the new file and open
again. This serves three purposes:

- **Compaction.** The old journal and its step records are no longer needed to
  open the coglet. Keep them elsewhere if you need the history.
- **Changing code.** A journal replays only with the code that wrote it. With
  `code`, the new journal starts with another manifest and other `/code/` files
  on the current state. Going back is a further checkpoint with the old code; it
  does not undo state, because outside effects have already happened.
- **Leaving out an event** that the guest can't handle, with `without`.

Files, other queued events, timers, open dispatches, used effect ids, the clock and
event numbers carry over. Answered dispatches do not: a repeated answer to one
is refused as unknown. Steps count from zero again, so use a new `trace_id`.
Replacement code must keep the coglet id and ABI version and subscribe to every
queued event. The catalog it is opened with must still have the operation of every
open dispatch and the kind of every queued event. The first frame of the new journal must equal what its setup
produces, so a journal opens only with its own checkpoint. State that hosted
delivery never creates, such as managed installs or surface epochs, is refused.

The runtime does not decide when to take a checkpoint or which code to run. The
set of used effect ids and `/data/inbox.jsonl` still grow for the life of the
coglet; a checkpoint keeps both.

Every refusal is an explicit `Err` that leaves durable state byte-identical.
Replay is deterministic: identical setup, catalog and calls yield an identical
committed state hash. Named tests: `cargo test --locked -p coglet-runtime --lib
hosted` (`hosted_refuses_non_catalog_and_reserved_events_without_state_change`,
`hosted_replay_is_deterministic_across_runs_and_reopen`,
`hosted_dispatch_outcome_round_trip`,
`hosted_rejects_required_builtin_action_once_with_permission_denied`,
`hosted_outcome_conflict_wins_over_validation_of_a_second_body`,
`hosted_surface_id_cannot_be_provisioned_as_a_binding`,
`hosted_trusts_the_host_for_selected_reads_without_a_grant`,
`hosted_lifecycle_gates_paused_stopped_and_code_pending`,
`hosted_deliver_outcome_after_reopen_is_idempotent_and_conflict_checked`,
`hosted_take_dispatches_crash_between_commit_and_host_receipt`).

## Historical results

Persisted action identity/operation/correlation select the result rule. A new
extension result may become an inbox observation only under the original epoch
AND current same-owner operation/resource grant. Late/revoked/reconnected results
remain durable effect audit but create no guest inbox/wake. Exact historical
retries do not re-dispatch effects or later disclose a suppressed result. Frozen
built-in historical receipt reconciliation is unchanged.

## Requirement-to-named-test matrix

Target: `cargo test --test integration -p coglet-runtime --locked `. -- trusted_extension_catalog::

| Requirement | Named executable proof |
|---|---|
| Actual embedded C pointers, default rejection, exact event/action WAL, size bounds and real event-woken WAMR | `embedded_trusted_catalog_start` (`--test embedded_trusted_catalog`, default/native-engine) |
| Closed start record, invalid pin/schema/owner/resource, startup no-service, live link stop and WAL pin fences | `embedded_trusted_catalog_failure_fences` (same target, default/native-engine) |
| Production daemon, private AF_UNIX, local URI schemas, exact pins, journal reopen | `CogletdTrustedExtensionCatalogTest` |
| Per-operation sibling args/value, missing event/read grant, wrong source/owner, multi-owner refusal | `CogletdTrustedExtensionCatalogTest` |
| Exact entry/direction/URI/resource advertisement, built-ins-only refusal | `CogletdTrustedExtensionCatalogTest` |
| Missing control/overlay/helper grants with positive controls | `CogletdTrustedExtensionCatalogTest` -> `extra::resource_matrix` |
| Disjoint same-namespace units, both daemon reads, reverse-order recovery and changed/missing pin refusal | `catalog_composition::same_namespace_daemon_reads_and_recovery_fence` |
| Artifact-local rules, every global collision, canonical pins and old distinct-namespace identities | `trusted_catalog::composition_tests` (library target) |
| Original durable read binding, sibling response refusal, reopen/no resampling/no invented event | `CogletdTrustedExtensionCatalogTest` -> `extra::daemon_reads` |
| Results use original dispatch, sibling outputs refused, pin fence across reopen | `CogletdTrustedExtensionCatalogTest` |
| Revoke, replacement epoch, kill and grantless reconnect retain audit without guest disclosure | `CogletdTrustedExtensionCatalogTest` -> `extra::fenced_results` |
| Original read correlation/operation plus wrong owner/input/output (direct Rust API) | `selected_read_reply_uses_original_correlation_operation` |
| Reserved/built-in overrides, unknown direction/resource/schema/IR, recursive/open schemas | `pinned_loader_rejects_untrusted_or_open_catalogs` |

Frozen regression gates are separate: `check-primary-abi.py` covers only 21 primary
ABI cases; `check-surface.py` covers frozen role-selected negotiation over socket
and C pointers, not operational qualification. `native_operational` exercises
actual C pointers and daemon/WAL lifecycle. Run workspace tests, native-engine
serial package tests, both clippy modes, fmt and diff checks. The fixture extension
target executes no native game code and establishes no acoustic/device qualification.

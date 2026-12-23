# Router-managed device lifecycle

`cogletd --router-service CONFIG.json` enrolls as `Role::Device` and serves the
router 2.0 management methods over authenticated `coglet/hub/0` framing.
ADR-0035 separates the current Git-tree identity from frozen router 1.0's CBOR
hashes; the ALPN suffix does not select that semantic version. Router 2.1 presence
is a separately owned extension, not qualified by this device lifecycle suite.
The device receives
`manage.patch`, `manage.tail_log`, `manage.read`, `manage.write`, `manage.pause`,
`manage.step`, `hub.install`, `hub.start`, `hub.stop`, `hub.status`, `hub.receipt`,
`hub.inbox` and `hub.cancel`. The action receiver has separate expiry/refusal
coverage; this list is not qualification of positive action execution.
This is the device path, not the CLI→router deployment operator.

## Admission and durability

- `manage.patch` uses bounded credit/chunk/end transfer and `PatchStore` in the
  same Authority database. It verifies the pinned router signature, complete
  encoded size/hash, canonical paths, resulting tree, base CAS and strictly
  increasing generation. No repository is created inside a coglet.
- For an uninstalled target, completion durably stages verified `/code` and the
  ORIGINAL operation receipt/audit. It creates no private namespace or guest
  execution. `hub.install.initial` identifies that exact applied root tree.
- Install rechecks current authority, the retained signed patch and local
  executable/manifest/provenance policy before creating the private WAL.
  `manifest.json`, `bin/step.wasm` and `build/provenance.cbor` must be present.
  Manifest admission intersects the local catalog/grants; no compiler runs on
  the device. The runtime's raw `/code` budget is 8 MiB, independently of the
  wire's 64 MiB encoded-patch limit. `/data` starts empty.
- Installed patches apply at the serialized runtime step boundary. Durable SQL
  admission fences later guest pinning; a runtime WAL completion is mirrored
  back into the original SQL receipt, not acknowledged as a second operation.
  Retained authority loss, supersession and preinstall cancellation are tested
  separately; admission or a caller timeout is not a successful application.
- Authority is operator-provisioned, never populated by a remote install proof.
  Application holds SQL writer → coordinator → WAL custody and checks exact
  peer, actor/ticket, method, generation, delegation and trusted expiry. Current
  patch/install checks use the retained original patch, not historical refs.
  Trusted time and caller reply deadlines are distinct: admitted durable work
  does not become failed merely because its RPC waiter timed out.
- Start revalidates the installed artifact, manifest grants and explicit kill
  state `{ "latched": false }`. Absent, unreadable or malformed state refuses
  start. Builds without `native-engine` refuse start; there is no mock fallback.
  Stop durably fences new execution immediately. A detached guest retains a
  queued stop receipt until its original journal reaches the safe boundary;
  the RPC waits without holding SQL/coordinator locks. Unknown guest outcomes
  remain fenced. Exposed physical effects cannot be retracted or invented.
- `hub.status` reports live tree/generation and durable runtime state, not a
  pushed/staged candidate. Mutation IDs retain exact original intent and scope;
  an identical authorized retry returns its original receipt without reversing
  later transitions. Changed intent or cross-ledger ID reuse conflicts.
  The bounded lifecycle ledger never evicts evidence and reserves its last
  slot for a stop. See [receipt semantics](hub-receipt.md).
- Manage read/write/pause/step use explicit per-method grants and operator path
  limits. Writes are CAS changes to permitted private paths, not code patches.
  `manage.tail_log` streams the committed ordered JSONL log bytes with durable
  byte cursors and bounded credit, rather than exporting a repository.
- Historical artifact/receipt bytes remain read-only recovery custody.
  Unresolved or corrupt retired operations fence startup before endpoint/guest
  admission. Historical data is not a current management wire alias.

## Configuration and runtime API

The default-enabled `device` feature exposes `DeviceHandler` and builds
`cogletd` plus the historical artifact-validation helper. Embedded C ABI
consumers select `default-features = false` with `native-engine` only, keeping
iroh/proto and desktop DNS dependencies out of iOS archives. Check normal
Apple dependency graphs with
`python3 crates/coglet-runtime/tools/check-embedded-dependencies.py`; hosted
archive linking and native platform execution remain separate gates.

`DeviceHandler::new(config, authority, validator_path, clock)` accepts protected
local pins, an already provisioned Authority, the trusted helper executable and
`Arc<dyn Fn() -> Option<u64> + Send + Sync>` (Unix seconds; `None` refuses).
The helper's existing `coglet-runtime-git-validator` executable name is retained
for historical installed-artifact validation, not live transfer admission.
`DeviceConfig` contains `hub`, `device`, private `wal_root` and `quarantine`,
`catalog`, `grants`, `kill_switch`, `targets`, optional `adapter` and optional
ADR-0033 producer `profile`. Each `TargetPin` includes `manage` limits, distinct
grant/delegation generations and optional native schedule.

The closed daemon JSON additionally supplies `identity_path`, `authority_path`,
`validator_path`, optional `invite` and `hub_addr`. It verifies device identity,
dials the pinned router and enrolls; startup does not provision authority.
A latched kill switch stops the daemon before it dials, except for enrollment-only
`home_peering` without a composition owner, which still enrolls and reports health.
Identity/invite bytes are never logged. Missing recovery-executor custody fails
closed. Boot artifact admission precedes endpoint readiness.

`share_service` is a trusted in-process coordinator handle, not a remote grant.
The optional adapter socket/binding/UID/coglet shares that coordinator. A running
receipt alone does not prove a guest step: native scheduling requires an
explicit schedule and a connected/granted adapter pump.

## Qualification and remaining gates

The Linux `device_lifecycle` suite uses actual encrypted iroh sessions, signed
patches and the production receiver with original SQL/WAL readback. Named tests:

| Requirement | Test |
|---|---|
| Applied root before install; immutable retry | `push_install_stopped_then_stop_and_repeat_receipt` |
| Explicit native start/stop | `install_start_running_stop_with_native_engine` |
| No-native refusal | `start_fails_closed_without_native_engine_and_stays_stopped` |
| Exact method/generation pins | `wrong_exact_method_and_wrong_generation_pins_are_denied` |
| Peer/actor/ticket/target denial | `unauthorized_peer_context_ticket_and_target_are_denied` |
| Installed artifact, not newer staging | `start_and_restart_revalidate_installed_artifact_not_newer_staged_ref` |
| Tampered or missing installed artifact | `start_refuses_tampered_retained_bundle_bytes`, `start_refuses_after_authority_loses_the_installed_artifact` |
| Durable state/receipt | `wal_restart_preserves_installed_and_stopped_state` |
| Actual daemon original-ID queued death/recovery | `installed_push_crash_reconciles_exactly_once`, `hub_receipt_cogletd_sigkill_recovers_original_scope_and_no_duplicate_install` |
| Daemon artifact loss/tamper refusal | `restart_revalidation_refuses_tampered_artifact` |

Managed safe-stop and unknown-attempt tests also live in `managed_lifecycle`;
manage/log/alias suites and the shared reference+mock corpus are separate.
Run complete default and serial `native-engine` packages, not only this target.
The decision is [ADR-0031](../../docs/adr/0031-manage-port-and-filesystem-patches.md); the whole-card ledger lives on the owning card.
Scoped tests do not close its remaining workspace, platform, exact-head CI,
independent whole-card review or merge-queue gates.

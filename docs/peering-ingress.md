# Opt-in daemon peering ingress

`coglet-hub serve STATE_DIR CONFIG.json` accepts an optional closed `peering`
object with `links` (1–64 entries). Each entry has exactly the fields of an
ADR-0046 `PeerLinkPin`: `household`, `local_router`, `remote_router`, `attending`.
The local router must equal `hub:<the persisted endpoint identity>`. Remote
identities must be distinct and unique. Entries must already match active durable
link pins in `STATE_DIR/kernel.db`; startup never activates pins or grants.

Route pins, origin attestations, all four capability policy layers, WorkLinks,
and legitimate signed Authority/delegation state must be provisioned separately
through existing trusted-local Store/Authority APIs. This configuration is not an
arbitrary capability profile map. Peering pins confer no execution authority.

When enabled the existing endpoint serves both frozen `coglet/hub/0` and
`coglet/peering/0`. Accepted allowlisted connections serve inbound enrollment
concurrently with reverse enrollment; production PeeringRouter performs admission.
Receiver logical deadlines use a process-local monotonic microsecond epoch,
never Unix authority time. A sender needs an independently established mapping
into that exact epoch; this ingress does not discover a runtime map or qualify
cross-restart deadline recovery. SQL work is off-reactor, with 32 concurrent
operations and at most 64 custody-ingestion attempts after each accepted route.
An unrelated inbox head remains untouched. Existing WorkRouter poison handling
consumes only authorized intent items. Ingestion errors leave custody intact and
stop the pass; no inbox clearing or startup replay is performed.

**Private ingress is disabled**, including explicit private claims and retained
private inbox heads. Omitting a private claim does not bypass retained peering
classification checks. This remains closed pending synchronous revoke/transport
write fence qualification. The daemon installs no native model/guest callback,
assign/complete consumer, or full application ask path. Without the optional
outbound driver described below, accepted requests remain `claimed`, not
completed. `peer.accepted` acknowledges peering admission, not execution or
guaranteed WorkRouter claim if a queue is blocked.

`tests/peering_serve.rs` launches the actual executable with on-disk preprovisioned
state and a real iroh peer. It checks mutual enrollment, exact retained request
custody, claimed-without-consumer state, malformed input, private/actor refusal,
foreign transport identity refusal and hub-ALPN coexistence. Synthetic nonprivate
fixture only; not full application completion or private qualification.

## Optional nonprivate live dispatch

The optional closed `peering.drive` object installs the real bounded WorkRouter
LiveDriver on selected mutually enrolled sessions. It has `epoch` (32 lowercase
hex digits), `initial_logical_us` (u64) and `peers` (1–8 exact configured remote
router identities). Each peer value has `receiver_clock_offset` (signed i64) and
optional `addresses` (0–8 socket addresses). Empty addresses mean accept-only;
nonempty addresses cause one authenticated outbound connection attempt on the
same endpoint/ALPN. Choose one dialing side. No discovery, wildcard peers,
automatic reconnect, new hub RPC, or automatic authority provisioning exists.

The trusted supervisor must establish the logical clock anchor and each exact
receiver mapping for this lifetime before starting either daemon. This finite
clock seam does not discover, authenticate or resume an actual cogletd runtime
clock. Do not enable it for a live Softmax session until that supervisor seam is
installed. Its synthetic tests use explicit fixture clock mappings, not proof
of application receiving-runtime epoch alignment.

An epoch is permanently reserved with audit in the same Store transaction before
listening (a lifetime cap of 1024 epochs fails closed without eviction). Reuse
fails closed, even after a clean shutdown. Drive startup also
refuses any retained WorkRouter item/message/staged item or peering inbox row:
it cannot remap historical work onto a fresh process clock. Such state requires
an explicit original-receipt/clock recovery path, which is not implemented in
this service. Do not delete records or change IDs to bypass the refusal. Each
configured peer consumes its mapping on its first connection, including failed
enrollment; later connections are refused without closing the original session.

The driver selects only active, nonprivate WorkLinks and uses ordinary
`peer.route` for retained request/cancel and independently authorized terminal
return. Four concurrent sends per selected peer (at most 32 in total), off-reactor
SQL checks, per-poll clock/deadline fences, periodic current Authority/policy
rechecks, and stream resets come from LiveDriver. Pending selection is not
authority, never calls crash recovery while another child owns an attempt, and
rotates past denied jobs instead of starving later work. Expiration retains
truthful local terminal/unknown-effect status; it never renews a deadline.

All private traffic stays disabled. The periodic nonprivate lease is not an
atomic cross-connection revocation/write fence or a private-data publication
lease. Local assign/complete are still trusted consumer APIs, not an installed
runtime adapter. Neither daemon invokes a guest or provider directly.

`actual_two_daemons_drive_original_request_cancel_and_terminal_return` runs two
actual `coglet-hub serve` subprocesses and verifies their installed forward,
cancel and return loops. Local admission and completion use explicitly synthetic
Store consumers, not Face or fast-loop. The test also covers identical request
retry, consumed-connection mapping, expiry before send, link refusal and restart
refusal. This is transport/receipt integration, not the required two-cogletd
voice/screen/overlay/memory/model/teardown application test.

## Native adapter seam probe (not installed)

`tests/support/work_adapter_probe.rs` is deliberately test-only; the hub library
exports no WorkAdapter service and neither daemon installs this probe. It speaks
ordinary granted surface frames with the pinned intent catalog, not the Rust
surface SDK (whose catalog remains built-in-only). It supports synthetic fixtures
with externally supplied clocks, one negotiation, no reconnect and no duplicate
actions. It uses the production Store action ledger described below for full
runtime-stamped envelopes and original correlations. Reopening a Store before
report delivery exercises that custody; it does not qualify socket reconnect,
daemon restart, provider execution or runtime epoch supervision.

The opt-in test
`adapter_slice::two_native_daemons_guest_request_peer_assign_guest_complete_peer_report`
launches two real native-engine `cogletd` processes and a mutually enrolled real
iroh peering connection between two Store routers. Neither setup seeds actions.
The origin WAT guest emits the request; the executor has no startup timer and
emits completion only after its first assigned-event wake. Reopened daemon WALs
must contain committed, nonzero-compute WAMR emission records, the assignment
input and the report's original (distinct) correlation. These are finite synthetic
ABI consumers, not the actual Face/fast-loop/memory guests or a Realtime session.
The peering fixture uses the bounded nonprivate LiveDriver, not the installed
`coglet-hub serve` supervision loop; the installed-loop test above is a separate proof.

Build a native daemon explicitly and select the probe explicitly:

```
cargo build --locked -p coglet-runtime --features native-engine --bin cogletd
cargo test --test work --locked -p coglet-hub  \ -- work_router::
  adapter_slice::two_native_daemons_guest_request_peer_assign_guest_complete_peer_report \
  -- --ignored --exact
cargo test --test work --locked -p coglet-hub  -- work_adapter:: --ignored
```

Set `COGLETD` to the exact native executable when using a separate target tree.
Default package tests do not count these ignored probes as native evidence.

The production `Store::work_router_assign_for` narrows assignment to the exact
current receiving Witness before release/state change and refuses private links.
The default regression
`adapter_authority::assignment_checks_exact_independently_valid_consumer_before_release`
uses two independently enrolled/current consumers in one Authority database,
checks no mutation on foreign receipt binding, an authorized positive control and
revocation. Legacy trusted-local `work_router_assign` remains available for
existing component callers; an adapter must use the receiver-bound variant.

## Durable adapter action custody (not installed)

`Store::work_adapter_act` retains the complete `act` body plus supervisor-bound
surface, original correlation and exact accept/rejection receipt in the SAME
Immediate transaction as the WorkRouter request/cancel/completion mutation.
Semantic refusals roll back tentative effects under a savepoint before retaining
a rejection; storage/audit failures roll back the entire transaction and leave
the original action ID retryable. No guest or provider callback runs here.

A trusted supervisor must authenticate the connection and stamp the surface.
Administrator `work_adapter_pin_epoch` pins exact role/coglet/Witness and adapter
clock expiry; current epochs increase, and `work_adapter_reserve_seq` reserves
source numbers durably before use. These are trusted-local Store APIs, not hub
RPCs or an installed supervisor. The ledger has 4096 permanent accepted/rejected
rows, 64 surfaces, 1024 epochs, 64-KiB envelopes and at most 128 sequence numbers
per reservation. Capacity fails closed with no eviction. New effects recheck
current Authority; a historical exact receipt is lookup-only metadata, even
after expiry/revocation, and NEVER renews execution or disclosure authority.

Report disclosure retrieves the original correlation and checks the adapter's
CURRENT epoch/Witness/expiry in the final writer transaction that materializes
current terminal bytes and current cancellation state. Peering authorization
still has its own snapshot; this is not atomic private transport publication.
Permanent-row triggers fence REPLACE collisions on both primary and secondary
request indexes, including when recursive delete triggers are disabled.

`work_adapter_custody` covers origin request/cancel atomicity, full-envelope
conflicts, durable refusals, restart, audit/storage repair, current-epoch refusal,
sequence permanence, REPLACE and finite/private refusal. The default
`adapter_custody_executor::executor_adapter_complete_is_atomic_progress_terminal_and_original_retry`
case uses real peering custody for executor progress, completion audit failure,
reopen and historical receipt replay; its consumer is still synthetic.

Do not promote the probe into serving code without current-authority socket
receipt reconciliation, grant-epoch supervision, source sequence/outcome delivery
recovery and absolute I/O deadlines. Neither daemon installs this adapter.
Most importantly, runtime translates only the outer action deadline: the nested
intent deadline remains in the guest runtime epoch. A live bridge must supervise
both runtime/Store mappings and preserve the immutable original intent tuple
across assignment and return; setting a caller-supplied offset to zero is not
proof of alignment. Actual fast-loop additionally requires independently current
gateway/provider authority. Its `llm.complete` manifest requirement cannot be
satisfied by assuming grants from multiple surface sessions compose. Softmax
startup must remain fail-closed until those installed seams exist.

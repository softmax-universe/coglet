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

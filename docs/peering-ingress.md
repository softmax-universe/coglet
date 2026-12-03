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
assign/complete consumer, outbound driver, or full application ask path. Accepted
requests remain `claimed`, not completed. `peer.accepted` acknowledges peering
admission, not execution or guaranteed WorkRouter claim if a queue is blocked.

`tests/peering_serve.rs` launches the actual executable with on-disk preprovisioned
state and a real iroh peer. It checks mutual enrollment, exact retained request
custody, claimed-without-consumer state, malformed input, private/actor refusal,
foreign transport identity refusal and hub-ALPN coexistence. Synthetic nonprivate
fixture only; not full application completion or private qualification.

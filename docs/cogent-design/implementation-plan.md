# From a fixed anatomy to a working cogent

This is a proposed implementation sequence based on *Open Questions on Coglet
Cogents* and its discussion. The first milestone is one user request that a
configured set of independent programs carries out, verifies and reports.
A second milestone changes one program under supervision and demonstrates
recovery. Neither requires the cogent to invent its own topology.

## Where decisions live

| Question | Edit here |
|---|---|
| What is a cogent, and who decides where a message goes? | [Cogent design](README.md) |
| What does one guest do and what must its host enforce? | [Program and runtime](coglets-and-runtime.md). Exact contracts live in the [ABI](../../spec/abi.md), [manifest](../../spec/manifest.schema.json), [namespace](../../spec/cogent-namespace.md), [router](../../spec/hub-protocol.md), [adapter](../../spec/surface-protocol.md) and [promotion](../../spec/promotion.md) specs. |
| How might attention, memory and learning cooperate? | [Example anatomy](cognitive-architecture.md). The [tickets spec](../../spec/tickets.md) owns the Factory protocol. |
| Which bodies and operations can a Minecraft helper use? | [CraftMax design](https://github.com/softmax-universe/craftmax/blob/main/docs/design.md) and its game schemas. The [server](https://github.com/softmax-universe/coworld-minecraft-api) owns access and world rules. |
| How does a group turn a job into verified software? | The factory provider owns job coordination and review. Coglet owns the [ticket boundary](../../spec/tickets.md). |

Keep portable contracts here. A product chooses guests, adapters, bindings,
skills and grants. A deployment supplies compatible artifacts, credentials and
placement. Adding a world should require only the product layer if the existing
contracts suffice. A reusable default anatomy, its distribution and the owner
of any shared coworld SDK remain open. An example guest or a diagram cannot
change a protocol.

## What a runtime can offer

Distinguish what the host implements, what it has connected, and what a
particular caller may use. A proposed list/get interface should return the
intersection for the caller. It must never enumerate other principals' grants.

| Resource | Authority and current boundary |
|---|---|
| Private computation | The ABI bounds access to private files, recorded time, random input, timers and logging. These confer no access to another guest's state or raw OS services. |
| Shared effects | Require explicit authority for messaging, management, model use and access outside private state. The host validates grants and budgets even when a guest chooses the operation. |
| Host service | A versioned runtime profile can implement a portable service. The [private database](../../spec/capabilities/database.md) is local to a guest. A shared store needs a separately authorized interface. [Read ABI 1.2](../../spec/abi-1.2.md) and the database extension are distinct profiles. |
| Adapter | The provider owns external credentials, physical effects and final refusal. A connected adapter may advertise more operations than this guest can use. Loss of a grant must stop new effects even after successful admission. |

The [runtime build](../../crates/coglet-runtime/Cargo.toml) selects engines.
Enable `native-engine` for the [WAMR interpreter](../../crates/coglet-runtime/src/execution/native_engine.rs).
Wasmtime is an optional verification path. A standalone adapter session proves
only that binding. Local member delivery additionally needs the router service
and namespace. Hosted placement on Cogora needs its own verification against
its installed versions. The [Rust actor model](../design/actor-composition/README.md)
and [guest kinds](../../sdk/coglet-kinds/) are different integration points.

## Integration baseline

The [service configuration](../../crates/coglet-runtime/src/router_service.rs)
loads the namespace and the [message dispatcher](../../crates/coglet-runtime/src/execution/cogent_messages.rs)
handles local delivery. Verify changes against each consumer's lockfile.
The reviewed [CraftMax lock](https://github.com/softmax-universe/craftmax/blob/b0188687d/Cargo.lock)
resolves Coglet at `3940f38`. For each
required change, verify compatibility, update the consuming pin and lock
if needed, rebuild the packaged host and guests, then check the effective
configuration on the target. Keep unrelated consumers on their existing pins.

## Work in dependency order

These are proposed acceptance cases. A passing simulation alone leaves the
corresponding installed path open.

1. **Prove one local graph in Coglet.** Extend the
   [message suite](../../crates/coglet-hub/tests/cogent_messages.rs) beyond
   its mock engine. Run two installed WAMR guests under the normal service.
   In `local_request_reply` restart after receiver selection, check one durable
   delivery and one correlated reply. In `local_refusal` remove each grant in
   turn, address a private child and try a foreign name. Check the specified
   failures and absence of effects. Preserve restricted domains.
2. **Expose effective capabilities in Coglet.** Compare the manifest and
   adapter catalog with current grants at activation and dispatch. Specify any
   missing query contract before extending the SDK. In `capability_loss`,
   revoke a mounted operation between lookup and use. Return a diagnosable
   failure to the caller and a scoped log to its supervisor. Reject malformed
   topology at startup. Keep a valid but temporarily unavailable target
   distinguishable from invalid configuration.
3. **Exercise policy independently.** In `fanout_partial_failure` add an
   ordinary router guest to the local graph, revoke one destination and
   demonstrate independent outcomes. Compare with the direct path. Measure
   delivery latency, drops and duplicates separately from work quality.
   For the first product proof run the [Minecraft acceptance sequence](https://github.com/softmax-universe/craftmax/blob/main/docs/design.md#coworld-minecraft-api)
   with a compatible pinned release. No remote namespace is needed.
4. **Complete owner control in Coglet.** The [owner operations](../../sdk/coglet-kinds/src/manage.rs)
   have a test host. Bind them to a real host with per-target grants,
   fault retention and audited recovery. In `supervised_revision` reject a
   sibling's patch, install an authorized candidate between steps, observe
   changed output, then fault and verify rollback and preserved data.
   [ManagedCell](../../crates/coglet-actors/src/cell.rs) tracks revisions.
   Changing revision metadata alone proves neither executable replacement nor
   enforcement of elapsed time and fuel. Test both limits on the chosen engine.
5. **Connect the factory only after authority is explicit.** A factory can
   independently prove a repository job. For `factory_candidate` bind one
   ticket to a target, base revision, tests and resulting artifact. Reject a
   stale result. Separate independent review, management authorization and
   post-install verification. A merged repository change alone cannot update
   a running guest. Decide who owns the ticket-to-job binding before building it.
6. **Extend placement when a second host is needed.** [Peer ingress](../peering-ingress.md)
   does not resolve arbitrary foreign members. Define who binds a global name
   to an authenticated peer, how grants survive or expire on moves, and how
   retries cross a restart. In `move_member` refuse incompatible hosts, fence
   the old writer and prove one correlated result across two hosts before
   advertising mobility.

Defer automatic discovery, subscription lifetimes, fork and delegation,
dynamic rematching and autonomous topology changes. For now pin shared stores
and routers to explicit owners. Decide how to retire or share a service before
allowing builders to create one. Treat quality evaluation for memory, routing
and learned skills as separate from transport correctness.

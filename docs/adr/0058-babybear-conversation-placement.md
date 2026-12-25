# ADR-0058: Where Babybear conversation send and reply run

- Status: Accepted (option 1) with the 2026-12-23 amendment below; implemented
  in the installed Work host, not deployed. Configuration and behavior are in the
  [hub README](../../crates/coglet-hub/README.md#conversation-ingress-adr-0058-local-3).
- Date: 2026-12-22
- Authors: Coglet contributors
- Related PR: PR containing this ADR.
- Supersedes / superseded by: none

## Amendment (2026-12-23)

The owner answered ask `00ec55b2481444d289e3eaba7e9fee39` with `approve_build`.
This supersedes the limits and open questions below where they differ.

- `conversation.reply.get` may return bounded `messaging.chat_message` reply text
  and a `messaging.chat_receipt`, only on the service-UID `local-3` socket.
- Queued sends survive runtime restart and session disconnect. They are still
  discarded at grant expiry and on a newer grant epoch, and are never replayed
  past either. A reboot fence (ADR-0070) and a changed owner, source or actor
  discard them too.
- Conversation keeps serving when the Work peer or listener ends. Work stays
  down until the host is restarted.

## Context

On 2026-12-22T07:33:02Z the owner approved limited Babybear service authority:
a `local-3` envelope, service-UID-only, with `conversation.send` and
`conversation.reply.get` (a bounded `chat_receipt` read), receipts in
`operator_operations`, a UID to (source, owner coglet, actor) mapping that only a
trusted local admin provisions, denial of unprovisioned UIDs, no device
impersonation, and unchanged `local-1` and `local-2`. This ADR does not reopen
that approval. Live deploy, cutover and WAL delete or reseed stay out of scope.

The open point is placement. The approval put the two operations on the hub
daemon's `operator.sock`. That daemon has no path to the runtime WAL where
`messaging.*` is admitted. Line numbers below refer to `main` at `ac9f616331f1`.

- `messaging.` is a reserved private kind
  ([catalog.rs:15-27](../../crates/coglet-extension-catalog/src/catalog.rs)).
- It is admitted only through the runtime receiver from a live surface session,
  after `provision_private_owner` binds one source to one owner coglet
  ([private-store-ingress.md](../../crates/coglet-runtime/private-store-ingress.md),
  [private_transfer.rs:139](../../crates/coglet-runtime/src/device/private_transfer.rs)).
  Generic enqueue and `hub.inbox` refuse it.
- A source search finds `provision_private_owner` called from tests, test support
  and examples only. Options 1 to 3 all need new trusted-admin wiring for it, the
  pinned messaging catalog on the runtime, and matching capabilities and grants
  on the session.
- The operator catalog is closed. It accepts `local-1` and `local-2` only
  ([operator.rs:37](../../crates/coglet-hub/src/operator.rs)) and has no
  conversation operation.
- `private-ownership-foundation` is off by default
  ([Cargo.toml:9,19](../../crates/coglet-hub/Cargo.toml)). Builds without it
  refuse private-store ingress.

### What "admitted" guarantees (options 1 to 3)

Admission is a WAL commit. It does not guarantee that the owner coglet will
process the event. The event is queued only if the coglet subscribes to its kind
([surface_events.rs:253-271](../../crates/coglet-runtime/src/execution/surface_events.rs)),
and a queued private event that no step has attempted is discarded when:

- the runtime restarts
  ([service_open.rs:432-447](../../crates/coglet-runtime/src/execution/service_open.rs));
- the session disconnects
  ([surface.rs:675-699](../../crates/coglet-runtime/src/surface.rs));
- a later session of the same source installs a newer grant epoch
  ([dispatch.rs:400-408](../../crates/coglet-runtime/src/execution/dispatch.rs));
- the grant behind it expires
  ([surface_events.rs:429-442](../../crates/coglet-runtime/src/execution/surface_events.rs)).

The source sequence highwater is kept, so the same frame cannot be replayed
([surface_events.rs:64-79](../../crates/coglet-runtime/src/execution/surface_events.rs)).
A send that must reach the coglet therefore needs a further mechanism in any of
these options. None is designed here.

### What the approved operations would and would not give Babybear

`messaging.chat_receipt` is `{request_id, delivered, message_id?}`
([messaging.catalog.v1.json:134-161](../../spec/products/babybear/messaging.catalog.v1.json)).
It carries no reply text. A source check of the private product repository found
no production producer of this record, and indicates that Babybear's
conversation needs reply text and does not yet depend on coglet for it. That
evidence is on the owner card.

## Decision

Use **option 1**: serve `conversation.send` and `conversation.reply.get` from the
installed Work host on a new service-UID-only socket, with the approved UID
mapping and `operator_operations` receipts. This changes the approved process and
socket and needs a `private-ownership-foundation` build. Nothing is implemented by
this ADR.

The approval does not widen the two operations. Until the owner decides
otherwise:

- `conversation.reply.get` reads `messaging.chat_receipt` only, not reply text.
- A send receipt claims admission to the WAL at most. It never claims that the
  coglet processed the message or that anyone received it.

### Open questions

1. Does Babybear need reply **text** (`messaging.chat_message`), or only the
   `delivered` flag? Text is outside the approved `conversation.reply.get`.
2. Who produces `chat_receipt` (or the reply), and through which admitted source?
   No production producer was found, so `conversation.reply.get` returns nothing
   until one exists.
3. Is a send receipt that means **recorded in the WAL**, not **processed** or
   **delivered**, acceptable? An admitted event can still be discarded (see
   above). In particular, the host must not end the source session while the
   event is still queued and unattempted.

## Alternatives

### Option 1: installed Work host with a new service-UID socket

Serve the two operations from the `work-installed-host` binary
([Cargo.toml:29-32](../../crates/coglet-hub/Cargo.toml)), which shares one
`Store` with in-process receivers
([installed_work.rs:644,765](../../crates/coglet-hub/src/installed_work.rs)).
Add a service-UID-only socket, a dedicated non-device source and a build with
`private-ownership-foundation`.

- Keeps the two operations, the admin-provisioned mapping and
  `operator_operations` (created when a `Store` is initialized,
  [lib.rs:158](../../crates/coglet-hub/src/lib.rs)).
- Changes the approved process and socket. The host would mint a surface session
  with no authenticated adapter link behind it. It already does this for work
  intents ([installed_work.rs:179-224](../../crates/coglet-hub/src/installed_work.rs)),
  which is precedent, not authority for private data.
- That existing session advertises only `intent.catalog.v1.json` and grants only
  `intent.assign` and `intent.complete`. Conversation needs the pinned messaging
  catalog on the runtime, its own capabilities and grants, and
  `provision_private_owner`.
- Private admission also requires non-empty `person`, `node` and `peer` values
  ([private_ingress.rs](../../crates/coglet-runtime/src/execution/private_ingress.rs),
  `private_ingress_context`). The approved mapping has none of them, so their
  meaning for a service UID must be defined.
- Heavy preconditions: an existing `kernel.db`, at least one pinned peer
  ([installed_work.rs:628-636](../../crates/coglet-hub/src/installed_work.rs)),
  an active executor work link with a witness
  ([installed_work.rs:653-690](../../crates/coglet-hub/src/installed_work.rs)).
  The host stops when its primary Work peer ends
  ([installed_work.rs:881](../../crates/coglet-hub/src/installed_work.rs)), so
  conversation availability would depend on an unrelated peer.
- The operator receipt and the WAL frame are separate commits, so a crash between
  them needs an idempotent reconcile. `admit_private_ingress` refuses a repeated
  event ID and stops at 4096 retained receipts per runtime
  ([private_ingress.rs:108-115](../../crates/coglet-runtime/src/execution/private_ingress.rs)).
- There is no disclosure operation for `chat_receipt`. The retained ingress
  receipt is custody only and needs a disclosure policy before exposure
  ([private_ingress.rs:137-141](../../crates/coglet-runtime/src/execution/private_ingress.rs)).

**Does Babybear's host run it?** Not established. A source check of the private
product repository did not show an installed host with
`private-ownership-foundation` enabled. No live host was inspected for this ADR.
Confirm this before any deployment.

### Option 2: hub-to-runtime private-ingress wire method

Keep the approved socket and receipts, and add a method that carries the write to
the runtime.

- Changes a frozen wire protocol ([hub protocol](../../spec/hub-protocol.md))
  and needs schema, fixtures and conformance work.
- The router would be able to originate private events. Local admission today is
  explicitly not a wire protocol or authentication API
  ([private_ingress.rs:1-2](../../crates/coglet-runtime/src/execution/private_ingress.rs)).
  The runtime would have to mint a session on the router's word.
- `device.dispatch` is not this method: it sends `device.command` to a connected
  enrolled device
  ([service.rs:711-786](../../crates/coglet-hub/src/operator/service.rs)).
- Largest security change. Not recommended.

### Option 3: Babybear as a surface adapter

The router-service runtime already accepts local adapters
([router_service.rs:75-77](../../crates/coglet-runtime/src/router_service.rs)):
a Unix socket with a configured UID, binding, target coglet and grants
([config.rs:284-292](../../crates/coglet-runtime/src/device/config.rs)). It
checks the peer UID and then opens a surface session on that runtime
([socket.rs:396-400](../../crates/coglet-runtime/src/socket.rs)). No new listener
code or synthesized session is needed. An unconfigured UID is refused, and the
source is a dedicated `surface:<hex>`, not a device.

**A send is fire-and-forget.** An adapter `event` has no reply
([surface protocol](../../spec/surface-protocol.md), message directions);
`accept` acknowledges an action and travels the other way. Babybear would get no
admission receipt and no delivery flag, and there is no `conversation.reply.get`
equivalent. Adding either needs a new adapter message (schema, fixtures and
conformance work) or a separate read path.

It also departs from the approval:

- No `local-3` and no `operator_operations` receipt. Babybear speaks the adapter
  protocol.
- **It gets the adapter role, not two operations.** The adapter sends
  `capabilities` and the authoritative `grants` snapshot, is the final authority
  on grants, answers the runtime's `read` and `act`, and owns `kill` for its
  link.
- **The actor is dropped.** `AdapterConfig` has no actor, and surface admission
  records source, owner, ownership epoch and kind only
  ([private_binding.rs:381-403](../../crates/coglet-runtime/src/private_binding.rs)).
  `bind_private_actor` is a separate call that governs export, not admission.

What limits that role:

- The binding permits one source and exactly one target coglet
  ([device_adapters.rs:37-47](../../crates/coglet-runtime/src/device/device_adapters.rs)).
- Capabilities must come from the runtime's trusted catalog, and grants may name
  only advertised operations and resources
  ([surface_authority.rs:477-524](../../crates/coglet-runtime/src/surface_authority.rs)).
- Private kinds need the owner provisioning. Provisioning only
  `messaging.chat_send` refuses other private events from this source.
- **`AdapterConfig.grants` is not that limit.** It is optional, falls back to the
  runtime's `grants`
  ([device_adapters.rs:29](../../crates/coglet-runtime/src/device/device_adapters.rs))
  and supplies the target's guest grants
  ([service.rs:22-47](../../crates/coglet-runtime/src/device/service.rs)). The
  adapter listener is not given it
  ([adapters.rs:91-93](../../crates/coglet-runtime/src/device/adapters.rs)), and
  the check of a `grants` message does not read it.

So Babybear could advertise and grant itself other entries in the trusted
catalog, send their non-private events to the target, and receive the target's
`read` or `act` requests for them. Restricting it to conversation needs either a
runtime catalog and target that expose nothing else, or a new enforced ceiling.

### Option 4: do nothing in coglet

- No new authority or private-data surface. The existing Babybear bridge keeps
  its current path.
- A cutover of Babybear conversation to coglet stays blocked.

### Not an option as is: `softmax/conversation/1`

The daemon already serves this transport when `app_presence` is configured
([main.rs:635-636,947-948](../../crates/coglet-hub/src/main.rs),
[conversation.rs:21](../../crates/coglet-proto/src/conversation.rs)). It does
return reply text (`speech_reply`), but it does not fit.

- It accepts exactly one pinned paired device
  ([conversation.rs:483](../../crates/coglet-proto/src/conversation.rs),
  [face_presence.rs:272](../../crates/coglet-hub/src/face_presence.rs)).
- Using that device's key would be device impersonation. Configuring Babybear's
  own key as `paired_device` forges no identity, but it registers a service as
  the Face device: it takes the only slot, supersedes another connection with
  that identity and marks the Face present
  ([face_presence.rs:283-296](../../crates/coglet-hub/src/face_presence.rs)).
  We treat that as impersonation in substance, which the approval excludes.
- Turns go to the app planner and domain bridge
  ([runtime.rs:123-183](../../crates/coglet-hub/src/app_presence/runtime.rs)),
  not to `messaging.*` in a runtime WAL. There is no durable send receipt.
- It is authenticated by iroh peer identity, not service UID. Text is limited to
  4096 bytes per turn or reply frame
  ([conversation.rs:217-235](../../crates/coglet-proto/src/conversation.rs)).

A separate service-principal profile of this transport would be a new security
boundary and needs its own decision.

## Consequences

Accepting this ADR changes no code, wire contract, schema, data or deployment.
Implementation is separate work, with its schema and spec changes. Reply text, a new reply producer or any wider
authority needs explicit owner approval. State freeze and WAL-safe migration
remain with their existing owner and are not part of this decision.

## Verification

This ADR is docs only: the structure check, the asset check and offline Markdown
links. An implementation must prove, for the chosen option: unprovisioned and
wrong UIDs are refused; Babybear cannot create or change its mapping; no path
impersonates a device; `local-1` and `local-2` are unchanged. With options 1 or
2, a send receipt also survives restart and retry without a second admission,
any reply read is bounded and limited to the mapped source and owner, and the
fate of an admitted but unprocessed send is defined and tested. With option 3,
Babybear cannot use any operation beyond the ones the owner approves for it.

## Approval

- Service authority: approved by the owner on 2026-12-22T07:33:02Z.
- Placement: on 2026-12-22 the owner answered Athena ask
  `9649e37161b945dc86f35904867563f8` with `approve_build` and no note. That ask
  recommended option 1.
- The same ask requested answers on reply text, its producer and the meaning of a
  send receipt. The answer gave none, so the open questions above stay open.

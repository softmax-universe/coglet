# ADR-0058: Where Babybear conversation send and reply run

- Status: Proposed
- Date: 2026-12-22
- Authors: Coglet contributors
- Related PR: PR containing this ADR. The owner decides in review; do not merge before that.
- Supersedes / superseded by: none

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
  ([catalog.rs:15-27](../../crates/coglet-runtime/src/catalog.rs)).
- It is admitted only through the runtime receiver from a live surface session,
  after `provision_private_owner` binds one source to one owner coglet
  ([private-store-ingress.md](../../crates/coglet-runtime/private-store-ingress.md),
  [private_transfer.rs:139](../../crates/coglet-runtime/src/device/private_transfer.rs)).
  Generic enqueue and `hub.inbox` refuse it.
- A source search finds `provision_private_owner` called from tests, test support
  and examples only. Options 1 to 3 all need new trusted-admin wiring for it.
- The operator catalog is closed. It accepts `local-1` and `local-2` only
  ([operator.rs:37](../../crates/coglet-hub/src/operator.rs)) and has no
  conversation operation.
- `private-ownership-foundation` is off by default
  ([Cargo.toml:9,19](../../crates/coglet-hub/Cargo.toml)). Builds without it
  refuse private-store ingress.

### What the approved operations would and would not give Babybear

`messaging.chat_receipt` is `{request_id, delivered, message_id?}`
([messaging.catalog.v1.json:134-161](../../spec/products/babybear/messaging.catalog.v1.json)).
It carries no reply text. Babybear's product code uses it for an adapter's
attestation that a chat provider accepted an outbound `chat_send`, not for an
assistant's answer. Its current chat bridge relays assistant reply **text** to
the chat. It sends `conversation.send` to the existing Babybear hub, not to
coglet-hub, so a coglet change is needed for a cutover, not to keep that bridge
running. Babybear code that can build a `chat_receipt` exists but is dormant,
and we found no production caller of it. Product repository evidence is on the
owner card; that repository is private.

## Decision

Proposed for the owner. Nothing is implemented by this ADR.

1. **Do not build yet (option 4) until questions 1 and 2 are answered.** As
   approved, `conversation.reply.get` would return no reply text, and nothing
   found would produce the record it reads.
2. If an admission receipt and a delivery flag are enough, and only a send path
   is needed first, use **option 3**: it reuses an authentication boundary that
   already exists.
3. If both approved operations are required with their approved shape, use
   **option 1** and accept its host preconditions.

This changes the earlier working recommendation of option 1, because of the
reply-text gap, the existing adapter socket (option 3) and the installed Work
host's preconditions (option 1).

### Questions for the owner

1. Does Babybear need reply **text** (`messaging.chat_message`), or only the
   `delivered` flag? Text is outside the approved `conversation.reply.get`.
2. Who produces `chat_receipt` (or the reply), and through which admitted source?
3. Is a send receipt that means **durably admitted**, not **delivered**,
   acceptable?
4. Which option below? Any of 1 to 3 changes something in the approval or the
   default build.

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

**Does Babybear's host run it?** Not established. The product repository stages
coglet-hub plus a router-service runtime, has an explicit installed-Work
execution mode, and has its own composition over `installed_work::Host` with both
features. Its staged runtime config provisions no targets or catalog, and we
found nothing that installs that composition with private inputs; its Home
admission check refuses them. No live host was inspected.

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
([socket.rs:396-400](../../crates/coglet-runtime/src/socket.rs)).

- No new socket, wire method or synthesized session. An unconfigured UID is
  refused. The source is a dedicated `surface:<hex>`, not a device.
- Needs a `private-ownership-foundation` build, a pinned target, the pinned
  messaging catalog, adapter grants and new admin wiring for
  `provision_private_owner`.
- Departs from the approval: no `local-3`, no `operator_operations` receipt.
  Babybear speaks the adapter protocol.
- No `conversation.reply.get` equivalent. A reply path would be further work.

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

Accepting this ADR as proposed changes no code, wire contract, schema, data or
deployment. Implementation needs a separate build card for the chosen option,
with its schema and spec changes. Reply text, a new reply producer or any wider
authority needs explicit owner approval. State freeze and WAL-safe migration
remain with their existing owner and are not part of this decision.

## Verification

This ADR is docs only: the structure check, the asset check and offline Markdown
links. An implementation must prove, for the chosen option: unprovisioned and
wrong UIDs are refused; Babybear cannot create or change its mapping; no path
impersonates a device; a send receipt survives restart and retry without a
second admission; any reply read is bounded and limited to the mapped source and
owner; `local-1` and `local-2` are unchanged.

## Approval

Owner decision pending. The 2026-12-22 approval covers the service authority
above, not a placement from this ADR. Record the chosen option, the answers to
the four questions and the accepting PR here.

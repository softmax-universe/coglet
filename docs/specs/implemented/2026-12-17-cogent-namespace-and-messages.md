---
id: cogent-namespace-and-messages
kind: spec
status: implemented
created: 2026-12-17
origin: human:rohit
subsystems: [rust_runtime, spec_docs]
requires_human_choice: true
---

# Cogent Namespace, Coglet Messages & Routes by Name

- **Related contracts:** [ADR-0040](../../adr/0040-hubs-and-coglets-on-unforged.md), [spec/hub-protocol.md](../../../spec/hub-protocol.md), [spec/abi.md](../../../spec/abi.md), [spec/conventions.md](../../../spec/conventions.md), [coglets and runtime](../../cogent-design/coglets-and-runtime.md)
- **Builds on:** [Erlang mail routing & external worker capabilities](2026-12-14-erlang-mail-routing-and-worker-capabilities.md). This spec reuses its table language and revision checks for coglets on one runtime, with names as targets. The hub's own tables and operations do not change.

## 1. Problem & Measurable Target

The design docs say a coglet sends a message either to a name (`addressed`, such as `cog://alice/memory`) or to whatever its configuration picks (`bound`). The code has no general way to do either between two coglets on one runtime:

- Coglets are known only by key. `cog://` names appear in docs, not in code.
- `hub.routing` targets workers by raw `coglet:<hex>` ID, so it is on its way to becoming a second addressing scheme.
- The only local coglet-to-coglet delivery is `dispatch_local_slow_route`, which handles one message name and is called only by a test.

**Measurable target**, for coglets on one runtime:

| | Before | After |
| --- | --- | --- |
| Ways to address a coglet from a local route table | none | its name |
| Message names deliverable between local coglets | 1, hardcoded | any the operator lists |
| Local delivery functions needed per new message name | 1 | 0 |
| New tables that record who belongs to whom | | 0 |

The change is additive. The guest ABI, the hub wire protocol and the manifest schema stay as they are, so no ADR is needed.

## 2. Black-Box Behavioral Contract & Edge Cases

### A. The operator's file is the namespace

The runtime host reads one JSON file at start. It is the only record of which coglets make up the cogent.

```json
{
  "name": "alice",
  "messages": ["task.submit", "task.done", "build.run", "build.done"],
  "members": [
    {"path": "speaker", "coglet": "coglet:<hex>", "domains": ["task"]},
    {"path": "factory", "coglet": "coglet:<hex>", "domains": ["task"]},
    {"path": "factory/builder", "coglet": "coglet:<hex>", "domains": ["build"]}
  ],
  "routes": "receive\n    {task, submit} -> worker(\"factory\");\n    {task, done} -> worker(\"speaker\")\nend\n"
}
```

1. A cogent owns **members**, and a member may own **children**. There are no deeper levels, which matches the existing rule that a supervisor cannot itself be a worker.
2. A name uses the existing `component` grammar, `[a-z][a-z0-9_]{0,31}`, and is unique under its parent. A coglet appears once. Every name refers to a real coglet; there are no label-only segments.
3. A name finds a coglet. It never grants anything. Grants stay keyed by coglet ID, so pointing a name at a different coglet does not carry the old one's permissions over.
4. An invalid file stops startup. Unknown fields, duplicate names or coglets, a child listed without its owner, more than 64 children for one parent, and a coglet this runtime does not host are all invalid.
5. The file changes only with a restart of the host. `routes` is optional. Without the file, behavior does not change.

### B. Addresses

A message carries an optional text key `to` in its action `args`. The common `action` envelope is closed, so `to` cannot be a new envelope field.

| Form | Starts at | Example |
| --- | --- | --- |
| `name` | the sender's own children | `builder` |
| `/name`, `/owner/name` | the sender's cogent | `/memory` |
| `cog://cogent/...` | the same, fully written | `cog://alice/memory` |
| `cog://cogent` | the cogent itself | `cog://alice` |
| `coglet:<hex>` | a reply only, see C.6 | |

1. There is no search path. Each form has exactly one starting point, so adding a name never changes what another address means.
2. **Children are private to their owner.** `/owner/name` resolves only when the sender is that owner or another of its children. Everyone else addresses the owner, whose route table decides what happens inside.
3. An unknown name and a private name both fail with `not_found`, so a sender cannot discover another coglet's children.
4. `cog://` with any cogent name other than the local one fails with `unavailable`.

### C. Sending and delivering

1. **Admission.** A listed message name is known to manifest admission as both an action and an event, so a sender may require it and a receiver may subscribe to it. It is not part of any adapter catalog. Loading fails if it is also an adapter operation or `slow.route`, or if its domain is in `RESERVED_NONDIVERTIBLE_DOMAINS` or is `hub`, `llm`, `manage`, `presence` or `intent`. Without that rule a coglet could send something that reads like a model reply or host receipt.
2. **Both ends must agree.** The sender's manifest requires the name and is granted it; otherwise `emit` itself returns permission denied and nothing is staged. The receiver's manifest subscribes to the name and is granted it; otherwise the send fails with `permission_denied`. There are no per-pair grants.
3. **Order of commits.** The router (a) resolves the receiver, (b) commits one Store audit row keyed by sender and action ID, holding `to` and the receiver but never the payload, (c) appends to the receiver's inbox, and (d) commits the sender's outcome. A retry or restart uses the receiver in the audit row, even if a route has changed since. If the audit row cannot commit, nothing is appended.
4. **What arrives.** The receiver gets one ordinary inbox row. The row ID is derived from the receiver, the sender and the action ID, as for `slow.route` today, so a repeated append is a no-op. A receiver cannot tell whether a message was addressed or routed. The other fields are:

   | Field | Value |
   | --- | --- |
   | `sender`, `event.source` | the sender's coglet ID, stamped by the runtime |
   | `event.kind` | the message name |
   | `event.payload` | `args` without `to` |
   | `event.correlation_id` | the action's, unchanged |
   | `event.seq` | the action's position in the sender's durable dispatch order, which increases strictly and is the same on every retry |
   | `event.logical_time` | the sender's logical time when it emitted the action |
   | journal actor of the append | the local router's own `hub:` ID, created with its Store. Never the remote hub's. |

5. **What the sender hears.** `action.outcome` is `succeeded` with an empty result once the append is durable. It means delivered, not handled. A refusal after `emit` arrives as `runtime.action_rejected`.
6. **Replies.** `to` may be the ID of a coglet that sent this one a message with the same `correlation_id`. Any other use of an ID fails with `permission_denied`. Both must still be in the file, also when a restart retries the reply. Replies skip route tables.
7. **Deadlines.** If the receiver's queue is full or it is recovering, the message stays pending until its deadline on the sender's clock, then fails with `deadline_exceeded`. Only the router ends a message. Once a receiver is recorded, the router looks for the row in that receiver's inbox before it reports a failure, so it never reports a delivered message as expired. If it cannot read the inbox yet, the message stays pending.
8. **Independence.** Adapter dispatch skips message names, so a stuck message does not delay adapter actions and the reverse. Order is kept per sender and receiver; a stuck message delays only later ones to the same receiver.
9. **No shared state.** Each end commits to its own journal, and the only thing that crosses is the inbox row. That keeps local delivery the same shape as a later remote one.
10. **No loops.** A message whose resolved receiver is its sender fails with `permission_denied`, however it was addressed or routed.
11. **Task scopes.** A sender that runs under a task scope is refused with `permission_denied`. A scope attaches to a whole coglet and cannot be detached, so passing it on would bind a shared receiver to its first caller.

### D. Routes target names

1. Every owner may have one route table, in the existing `receive ... end` language. `worker("builder")` names the owner's child. The check is made where the router stores a table, not in the shared parser, so `CogletMailRouter` is unaffected. A target that is not a name of the owner's child is `invalid`, which rules out raw IDs.
2. **A message for an owner passes through its table once.** That is a message addressed to the owner, or one that a child sent without a `to`. The target is the owner (`self`) or one of its children. Routing only moves down the tree. An owner without a table receives everything itself.
3. `routes` in the file is the cogent's own table. It handles `cog://alice` and messages that members send without a `to`. The cogent is not a coglet, so `self` is `invalid` there. A message that matches no clause, or that arrives when there is no table, fails with `not_found`.
4. An owner listed in the file changes its own table by emitting the existing `hub.routing` action, with the same arguments and revision check. The local router applies it in emit order with the owner's messages. On `conflict`, the rejection's `error.details` carries the current `revision` and `source`, so an owner that lost track can recover without a separate read. `hub.routing` from any other coglet goes to the hub as today.
5. A change affects only messages whose receiver is not recorded yet.
6. A table may send a message domain to a child only if the file lists that domain for it. Reserved domains still cannot be diverted.
7. If a restart with a changed file removes a child or one of its domains, the clauses that relied on it become `self`, as today, and the revision advances.

### E. Where the router runs

The router runs in the runtime's process, because the hub protocol has no request for a coglet to send a message. `coglet-runtime` defines a small interface and `coglet-hub` implements it over a local Store, so `coglet-runtime` still does not depend on `coglet-hub`.

It is a new hook, not `router_service::Composition`. That one has a single slot, requires installed Work, and starts only after the remote hub has accepted the device. The message router starts once the local coglets have recovered, and does not need the remote hub to be reachable.

### F. Non-goals

- Members on another device or hub, and cogent names other than the local one. These need a wire change and an ADR.
- Local delivery of adapter events to an owner's children. A coglet still gets only the adapter events it is granted.
- Messages from scoped senders. `slow.route` and its local path stay as they are until scopes can travel with one message.
- Presence. Its members and routing are unchanged and separate from this file.
- The hub's `worker.capability.*` operations, which still link workers on other devices by ID.
- Coglets that add members, change the cogent's own table, or create coglets.

### G. Choices for the reviewer

1. Private children (B.2). The alternative lets any member address `/factory/builder` directly, which is simpler to debug but lets callers depend on the factory's internals.
2. Grants by message name at each end (C.2), not per pair. A pair list would be stricter but is another thing to keep in step with names.
3. Two ways to link a worker remain for now: by name in this file for local coglets, by ID on the hub for remote ones. They can merge only when names cross devices.

## 3. Executable Acceptance / Blind-Check Command

```sh
cargo test --locked -p coglet-types --test mail_routing && \
cargo test --locked -p coglet-runtime --test mail_routing && \
cargo test --locked -p coglet-hub --test cogent_messages && \
cargo test --locked -p coglet-hub --test external_worker_routing && \
cargo test --locked -p coglet-fast-loop-reference --test concierge && \
python3 scripts/check_structure.py && \
python3 scripts/ci/check_file_loc.py --base origin/main
```

`cogent_messages` is new and runs real `RuntimeService` journals. The other tests exist and must keep passing. It must include these cases:

- `invalid_files_stop_startup`
- `private_and_unknown_names_fail_identically`
- `a_listed_message_passes_admission_at_both_ends`
- `message_cannot_imitate_a_host_reply`
- `crash_after_each_commit_delivers_once_to_the_recorded_receiver`
- `a_delivered_message_is_never_reported_expired`
- `full_receiver_blocks_only_its_own_messages`
- `id_is_accepted_only_for_a_matching_reply_between_current_members`
- `scoped_sender_is_refused`
- `messages_flow_while_the_remote_hub_is_unreachable`
- `addressed_and_routed_messages_have_identical_inbox_rows` (slice 2)
- `owner_rewires_its_children_and_recovers_from_conflict` (slice 2)
- `routing_back_to_the_sender_is_refused` (slice 2)

## 4. Subsystem Touch-Set

- `rust_runtime`: `crates/coglet-runtime/`, `crates/coglet-hub/`
- `spec_docs`: a new `spec/cogent-namespace.md` with sections A to D as normative text, and a link to it from `spec/hub-protocol.md`
- No change to root `Cargo.toml`, workflows or the `conformance/` layout

## 5. Decomposition Slices

Each slice works on its own. They are separate because together they would exceed 1,500 changed lines.

| Slice | Title | Subsystems | Depends on | Done When |
| --- | --- | --- | --- | --- |
| 1 | Names and addressed messages between coglets on one runtime (A to C and E; a file with `routes` is refused; `<= 1,500` LOC) | `rust_runtime`, `spec_docs` | none | The section 3 command passes with every case not marked slice 2. |
| 2 | Route tables that target names, and messages without `to` (D; `<= 1,500` LOC) | `rust_runtime`, `spec_docs` | Slice 1 | The whole section 3 command passes. |

## 6. Delivery Record

[`spec/cogent-namespace.md`](../../../spec/cogent-namespace.md) is the normative
text. It also records the choices this document left open.

| Slice | Delivered by | Contents |
| --- | --- | --- |
| 1a | [PR 1512](https://github.com/softmax-universe/coglet/pull/1512) | Operator file, address resolution (A, B), `spec/cogent-namespace.md` and its link from `spec/hub-protocol.md` |
| 1b | [PR 1553](https://github.com/softmax-universe/coglet/pull/1553) | Delivery and the local router (C, E) |
| 2 | [PR 1569](https://github.com/softmax-universe/coglet/pull/1569) | Route tables and messages without `to` (D) |

Slice 1 landed as two PRs. Each PR is under 1,500 changed lines; 1a and 1b
together are over it. None of the three changes the root `Cargo.toml`, workflows
or `conformance/`. The router's Store tables hold its actor ID, audit rows and
route tables; none records who belongs to whom.

The section 3 command exited 0 on Linux (x86_64, Rust 1.100.0) at `main`
`b95152e7d850238a4e4a2710c63bbb12797f3adc`:

| Test target | Passed |
| --- | --- |
| `coglet-types` `mail_routing` | 6 |
| `coglet-runtime` `mail_routing` | 8 |
| `coglet-hub` `cogent_messages` (all cases listed in section 3) | 13 |
| `coglet-hub` `external_worker_routing` | 4 |
| `coglet-fast-loop-reference` `concierge` | 14 |

`check_structure.py` reported 0 findings and `check_file_loc.py` passed.

Limits of this record:

- Messages flow only under the `cogent-host` binary. Plain `cogletd` validates
  the file but sends none.
- Database targets are not admitted with message names
  ([PR 1553](https://github.com/softmax-universe/coglet/pull/1553)). The router
  service configures none.
- No test drives a native guest through `cogent-host`; delivery is tested over
  real `RuntimeService` journals.
- Nothing here shows that any live host runs `cogent-host`.

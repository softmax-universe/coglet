# Cogent namespace, coglet messages and routes by name

Names for the coglets of one cogent on one runtime, and messages between them.
MUST/SHOULD follow RFC 2119. Grammars come from
[common conventions](conventions.md). The guest ABI, the
[router protocol](hub-protocol.md) and the manifest schema do not change.
Approval and rationale:
[cogent namespace and messages](../docs/specs/implemented/2026-12-17-cogent-namespace-and-messages.md).

## A. The operator's file is the namespace

The runtime host MUST read one JSON file at start. It is the only record of which
coglets make up the cogent. `cogletd --router-service` takes its path from the
optional `cogent_namespace` key of its configuration.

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

1. A cogent owns **members**, and a member may own **children**. There are no
   deeper levels, which matches the rule that a supervisor cannot itself be a
   worker.
2. A name uses the `component` grammar and is unique under its parent. A coglet
   appears once. Every name refers to a real coglet; there are no label-only
   segments. The cogent's `name` is a `component`, each entry of `messages` is a
   `capability-name` allowed by C.1, and each entry of `domains` is a
   `component`.
3. A name finds a coglet. It never grants anything. Grants stay keyed by coglet
   ID, so pointing a name at a different coglet does not carry the old one's
   permissions over.
4. An invalid file MUST stop startup. Unknown or repeated fields, duplicate
   names, coglets, messages or domains, a child listed without its owner, more
   than 64 children for one member, and a coglet this runtime does not host are
   all invalid. A runtime hosts the coglets pinned in its `targets`. So is a
   `routes` that does not parse or that D.3 and D.6 do not allow.
5. The file changes only with a restart of the host. `routes` is optional; every
   other field is required. Without the file, behavior does not change.

## B. Addresses

A message carries an optional text key `to` in its action `args`. The common
`action` envelope is closed, so `to` cannot be a new envelope field.

| Form | Starts at | Example |
| --- | --- | --- |
| `name` | the sender's own children | `builder` |
| `/name`, `/owner/name` | the sender's cogent | `/memory` |
| `cog://cogent/...` | the same, fully written | `cog://alice/memory` |
| `cog://cogent` | the cogent itself | `cog://alice` |
| `coglet:<hex>` | a reply only, see C.6 | |

1. There is no search path. Each form has exactly one starting point, so adding a
   name never changes what another address means.
2. **Children are private to their owner.** `/owner/name` resolves only when the
   sender is that owner or another of its children. Everyone else addresses the
   owner, whose route table decides what happens inside.
3. An unknown name and a private name MUST both fail with `not_found`, so a
   sender cannot discover another coglet's children. Any other text that names
   nothing fails the same way, as does every name from a sender the file does not
   list.
4. `cog://` with any cogent name other than the local one fails with
   `unavailable`.

## C. Sending and delivering

1. **Admission.** A listed message name is known to manifest admission as both an
   action and an event, so a sender may require it and a receiver may subscribe
   to it. It is not part of any adapter catalog. Loading MUST fail if it is also
   an adapter operation or `slow.route`, or if its domain is in
   `RESERVED_NONDIVERTIBLE_DOMAINS` or is `hub`, `llm`, `manage`, `presence` or
   `intent`. Without that rule a coglet could send something that reads like a
   model reply or host receipt.
2. **Both ends must agree.** The sender's manifest requires the name and is
   granted it; otherwise `emit` itself returns permission denied and nothing is
   staged. The receiver's manifest subscribes to the name and is granted it;
   otherwise the send fails with `permission_denied`. There are no per-pair
   grants.
3. **Order of commits.** The router (a) resolves the receiver, (b) commits one
   Store audit row keyed by sender and action ID, holding `to` and the receiver
   but never the payload, (c) appends to the receiver's inbox, and (d) commits
   the sender's outcome. A retry or restart uses the receiver in the audit row,
   even if a route has changed since. If the audit row cannot commit, nothing is
   appended.
4. **What arrives.** The receiver gets one ordinary inbox row. The row ID is
   derived from the receiver, the sender and the action ID, as for `slow.route`,
   so a repeated append is a no-op. A receiver cannot tell whether a message was
   addressed or routed. The other fields are:

   | Field | Value |
   | --- | --- |
   | `sender`, `event.source` | the sender's coglet ID, stamped by the runtime |
   | `event.kind` | the message name |
   | `event.payload` | `args` without `to` |
   | `event.correlation_id` | the action's, unchanged |
   | `event.seq` | the action's position in the sender's durable dispatch order, which increases strictly and is the same on every retry |
   | `event.logical_time` | the sender's logical time when it emitted the action |
   | journal actor of the append | the local router's own `hub:` ID, created with its Store. Never the remote hub's. |

5. **What the sender hears.** `action.outcome` is `succeeded` with an empty
   result once the append is durable. It means delivered, not handled. A refusal
   after `emit` arrives as `runtime.action_rejected`.
6. **Replies.** `to` may be the ID of a coglet that sent this one a message with
   the same `correlation_id`. Any other use of an ID fails with
   `permission_denied`. Both must still be in the file, also when a restart
   retries the reply. Replies skip route tables.
7. **Deadlines.** If the receiver's queue is full or it is recovering, the
   message stays pending until its deadline on the sender's clock, then fails
   with `deadline_exceeded`. Only the router ends a message. Once a receiver is
   recorded, the router looks for the row in that receiver's inbox before it
   reports a failure, so it never reports a delivered message as expired. If it
   cannot read the inbox yet, the message stays pending.
8. **Independence.** Adapter dispatch skips message names, so a stuck message
   does not delay adapter actions and the reverse. Order is kept per sender and
   receiver; a stuck message delays only later ones to the same receiver.
9. **No shared state.** Each end commits to its own journal, and the only thing
   that crosses is the inbox row. That keeps local delivery the same shape as a
   later remote one.
10. **No loops.** A message whose resolved receiver is its sender fails with
    `permission_denied`, however it was addressed or routed.
11. **Task scopes.** A sender that runs under a task scope is refused with
    `permission_denied`. A scope attaches to a whole coglet and cannot be
    detached, so passing it on would bind a shared receiver to its first caller.

## D. Routes target names

1. Every owner may have one route table, in the existing `receive ... end`
   language. `worker("builder")` names the owner's child. The check is made where
   the router stores a table, not in the shared parser, so `CogletMailRouter` is
   unaffected. A target that is not a name of the owner's child is `invalid`,
   which rules out raw IDs. An owner here is a member with children.
2. **A message for an owner passes through its table once.** That is a message
   addressed to the owner, or one that a child sent without a `to`. The target is
   the owner (`self`) or one of its children. Routing only moves down the tree.
   An owner without a table receives everything itself, and so does one for a
   message that matches no clause. A message that the cogent's table sends to
   an owner is a message for that owner. Patterns match the message name and
   the payload without `to`.
3. `routes` in the file is the cogent's own table. It handles `cog://alice` and
   messages that members send without a `to`. The cogent is not a coglet, so
   `self` is `invalid` there. A message that matches no clause, or that arrives
   when there is no table, fails with `not_found`.
4. An owner listed in the file changes its own table by emitting the existing
   `hub.routing` action, with the same arguments and revision check. The local
   router applies it in emit order with the owner's messages: a change waits
   while an earlier message still has to pass through the table, and what the
   owner emitted after the change waits with it. On `conflict`, the
   rejection's `error.details` carries the current `revision` and `source`, so an
   owner that lost track can recover without a separate read. `hub.routing` from
   any other coglet goes to the router hub as today. The owner's manifest
   requires `hub.routing` and is granted it. A succeeded change reports
   `{revision}` as its result. The revision is the SHA-256 of the canonical
   source, and a first table starts from `receive Msg -> self end`. A scoped or
   expired owner is refused as in C.7 and C.11. The new table, its audit row
   and the record of the action commit together.
5. A change affects only messages whose receiver is not recorded yet.
6. A table may send a message domain to a child only if the file lists that
   domain for it. Reserved domains still cannot be diverted. A clause that sends
   to a child therefore starts its pattern with a literal domain. Any other
   fails with `permission_denied`.
7. If a restart with a changed file removes a child or one of its domains, the
   clauses that relied on it become `self`, as today, and the revision advances.

## E. Where the router runs

The router MUST run in the runtime's process, because the router protocol has no
request for a coglet to send a message. `coglet-runtime` defines the
`MessageStore` interface and `coglet-hub` implements it over a local Store, so
`coglet-runtime` does not depend on `coglet-hub`.

The `cogent-host <config>` binary of `coglet-hub` runs `cogletd
--router-service` with the router, and keeps its Store in `cogent-router.db`
beside `authority_path`. Plain `cogletd` validates the file but admits and sends
no message. The router starts once the local coglets have recovered, and MUST NOT
need the router hub to be reachable. It delivers nothing while the kill switch is
latched.

# Cogent cognitive architecture

Part of the [cogent design](README.md): the coglets that do the cogent's
thinking and learning, and how they are wired. None of them is a centre. Every
runtime runs a **hub**, a router and an optimizer, and every other coglet
reaches the rest through its hub's router
([ADR-0036](../adr/0036-distributed-cogent-and-presence.md),
[ADR-0040](../adr/0040-hubs-and-coglets-on-unforged.md)).

## Who talks to whom

![Face exchanges intents with app coglets on the device and feature requests with the router; the router and the optimizer use memory and file tickets with the factory, wherever those coglets run.](diagrams/calls.svg)

*Teal arrows are families of messages between two coglets, with the calls
listed beside them. Blue arrows are the manage port, which is separate: a
patch going in to a coglet, and logs streaming out of one. The full list is in
the table below.*

| From | Message | Payload | To | Carried by |
|---|---|---|---|---|
| Face | `intent.request` | `UserIntent` | an app coglet | their runtime's router |
| app coglet | `intent.report` | `IntentReport` | Face | their runtime's router |
| Face | `feature.request` | `FeatureRequest` | router | their runtime's router |
| router | `feature.request` | `FeatureRequest` | optimizer | their runtime's router |
| router, optimizer | `feature.update` | `FeatureUpdate` | Face | their runtime's router |
| optimizer | `ticket.submit`, `.update`, `.answer`, `.amend`, `.cancel`, `.result` | ticket requests | factory | the routers of their hubs |
| factory | `ticket.receipt`, `.update`, `.result` | ticket reports | optimizer | the routers of their hubs |
| optimizer | `patch` | a `Candidate` | any coglet | the manage port, through the router |
| optimizer | `tail_log`, `read_state` | | its hub's router | the manage port |
| router, optimizer | `memory.write`, `memory.query` | `MemoryWrite`, `MemoryQuery` | memory | the routers of their hubs |
| memory | `memory.result` | `MemoryResult` | the asker | the routers of their hubs |
| attending router, owner | `presence.set` | `PresenceChange` | router | the router |
| any coglet, usually an absent one | `presence.request` | `PresenceRequest` | attending router | the router |
| router | `presence.check_in` | `CheckIn` | attending router | the router |

## Where everything runs

![The user's machine runs a hub (router and optimizer), Face and the coglets for its apps; a Softmax-hosted runtime runs a hub, the factory and memory; the two hubs' routers peer.](diagrams/deployment.svg)

*One possible placement. On the user's machine, a runtime hosted by any app (the
Softmax app here) runs a hub, Face and the coglets for its apps, next to their
adapters. A Softmax-hosted runtime runs another hub, the factory and memory.
Neither is the centre: the two hubs' routers peer, and any coglet could run on
either runtime.*

## FaceCoglet

The coglet the user deals with. It listens to gestures and voice, records the
screen (with the user's permission), and talks to the user itself. It can drive
an app a little, for small and obvious things, but mostly it asks the right
coglet to act. On a Mac with the Softmax app it subscribes to that app's
push-to-talk and voice events and controls the floating orb; other host apps
offer their own adapters. Voice is transcribed on the user's machine or sent from there
straight to the speech provider; it does not pass through Softmax infrastructure.

### `FaceCoglet`

```idl
FaceCoglet
  subscribes  speech.start, speech.partial, speech.end, speech.position, speech.barge_in,
              speech.tool_call
  needs       speech.speak_chunk, speech.stop, speech.backchannel, speech.session_open,
              speech.session_close, speech.tool_result, expression.set_expression,
              llm.complete, intent.request, feature.request
  owns        audio.mic, audio.speaker, display.face

  on        speech.end          SpeechEnd
            Decide which app the request is for, or ask. Send that app's coglet a UserIntent
            and acknowledge aloud.
  on        speech.barge_in     SpeechBargeIn
            The adapter already stopped the audio. Record how far playback got.
  provides  intent.report       IntentReport    addressed
            Tell the user the result. On `needs_help`, ask the user to explain or demonstrate,
            then send a FeatureRequest.
  provides  feature.update      FeatureUpdate   addressed
            Tell the user when a new ability has arrived.
  calls     intent.request      UserIntent      addressed
  calls     feature.request     FeatureRequest  bound
```

### Face types

```idl
UserIntent
  # Face to an app coglet: the user wants this done.
  to        CogletId            The app coglet the request is for.
  intent    Id
  text      str 1..4096 chars   What the user asked, for example "make me a torus".
  context   ProfileMap?         Anything Face already knows that helps.

IntentReport
  # App coglet to Face. Sent on each change of state.
  to        CogletId
  intent    Id
  state     "working" | "done" | "failed" | "needs_help"
  summary   str                 One or two plain sentences Face can say aloud.
  question  str?                Present with `needs_help`: what the coglet does not know.

FeatureRequest
  # Face to the router: an app coglet could not do something the user wants.
  request      Id
  coglet       CogletId         The app coglet that needs the new ability.
  text         str              What the user asked for.
  guidance     str              The user's explanation, in their words.
  context      [ContextRef]     References to the transcript and to what the user did. Never
                                raw content.

FeatureUpdate
  # Router to Face.
  to        CogletId
  request   Id
  state     "received" | "building" | "shipped" | "failed"
  summary   str                 One or two plain sentences Face can say aloud.
```

> **Settled (2026-12-01):** The **optimizer** owns filing tickets with the
> factory (`ticket.submit` / `.update` / `.answer` / `.amend` / `.cancel` / `.result`) and
> applying or rolling back the resulting patches through the target coglet's
> manage port. The **router** handles real-time fast-loop routing, presence, and
> forwarding `feature.request`s and `feature.update`s.

## FactoryCoglet

Takes tickets and produces artifacts: a new skill, a changed coglet. It tests
its work, for example against a local simulator of the target app, before it
reports. It does not apply its own output; it returns a patch and the optimizer
applies it. The scheduler that does the work is reached
through a factory adapter, so it can be replaced.

### `FactoryCoglet`

```idl
FactoryCoglet
  subscribes  worker.progress, worker.question, worker.done
  needs       worker.dispatch, worker.cancel, ticket.receipt, ticket.update, ticket.result
  owns        (nothing)

  provides  ticket.submit       TicketSubmit    bound
            Admit a new ticket, answer with `ticket.receipt`, then dispatch.
  provides  ticket.answer       TicketAnswer    bound
  provides  ticket.amend        TicketAmend     bound
  provides  ticket.cancel       TicketCancel    bound
  provides  ticket.update       TicketSubscribe bound
  provides  ticket.result       TicketRead      bound
  on        worker.progress     WorkerProgress
  on        worker.question     WorkerQuestion
  on        worker.done         WorkerDone
  calls     ticket.receipt      TicketReceipt   addressed
  calls     ticket.update       TicketUpdate    addressed
  calls     ticket.result       TicketResult    addressed
```

### `Ticket`

From [the draft ticket contract](../../spec/tickets.md). The shapes below are a
readable projection, not a new transport or grant. Contains no provider, model,
worker-profile, gateway or board fields. The current private trusted-local
`factory.ticket` reducer is not this six-operation draft API.

```idl
Ticket
  target        TicketTarget
  goal          TicketGoal
  context       [ContextRef]
  capabilities  TicketCapabilities
  gates         TicketGates
  budget        TicketBudget

TicketTarget
  coglet  CogletId  The coglet to change.
  repo    str       Immutable enrolled build-source registry identifier.
  base    TreeHash  The installed /code tree, not a source Git commit.

TicketGoal
  description  str                     The request in plain words.
  acceptance   [str] at least 1 items  Testable criteria, written by whoever files the ticket.

ContextRef
  kind  "world_snapshot" | "transcript" | "trace" | "document"
  ref   str                             An immutable, access-controlled reference. Never raw
                                        content.

TicketCapabilities
  edit_paths   [str]  Repo-relative roots the work may edit. Empty means analysis only.
  manage_read   bool
  manage_write  bool

TicketGates
  required        ["journal_replay" | "headless_game"]
                    Always includes `journal_replay`.
  human_approval  bool

TicketBudget
  time_ms           positive u64
  spend_microunits  positive u64      Millionths of `currency`. A hard ceiling.
  currency          str /^[A-Z]{3}$/

TicketState = "queued" | "planning" | "building" | "gate_running" | "needs_input" | "cancelling" | "done" | "failed" | "abandoned"
```

### Ticket requests

From the optimizer to the factory. Every request also carries `version:"0.1"`,
`correlation_id` and `op` (`submit`, `update`, `answer`, `amend`, `cancel`, or
`result`). Routing/recipient identity is outside these closed payloads. Mutation
`expected_revision` is positive; `after_seq` may be zero. All records reject
unknown fields. See the CDDL/JSON Schema and fixtures for exact constraints.

```idl
TicketSubmit
  ticket  Ticket

TicketAnswer
  ticket_id          Id
  expected_revision  u64
  question_id        Id
  answer             str

TicketAmend
  ticket_id          Id
  expected_revision  u64     The call fails with `conflict` if the ticket has moved on.
  ticket             Ticket  A complete replacement, not a patch. The target cannot change.

TicketCancel
  ticket_id          Id
  expected_revision  u64
  reason             str

TicketSubscribe
  # op:"update". Subscribe/reconnect; replay every durable seq after after_seq.
  ticket_id  Id
  after_seq  u64  Zero replays from the start.

TicketRead
  # op:"result". Read latest durable result; unavailable until one exists.
  ticket_id  Id
```

### Ticket reports

The `Candidate` in a finished ticket is what gets applied: its built policy tree
becomes the `revision` of the [`Patch`](coglets-and-runtime.md#manage-port) sent
on the target coglet's manage port. It is a filesystem tree hash, not a Git commit.

Factory to the submitter. Every report includes `version:"0.1"` and
`correlation_id`; recipient routing is outside these closed payloads. Revisions
and report sequence numbers are positive uint64. Receipts carry exactly one of
receipt (ok) or error (not ok); result fields are conditional on state.

The adapter intersects edit/manage ceilings with current grants and rechecks
context-reference access on every disclosure; a reference never grants access
to `/data` or a private store. Effective gates are the union with target policy,
and human approval is OR. Cumulative caps start at original admission, include
needs-input pauses and in-flight spend reservations, and never reset on amendment,
restart or retry. Amend cannot change target/base or expand authority without
separate authorization. Cancel fences the revision and reports `cancelling` until
remote quiescence is confirmed. Progress/errors contain no raw private observations.

```idl
TicketReceipt
  # The answer to submit, answer, amend or cancel. It carries the same `correlation_id` as the
  # request it answers.
  op       "submit" | "answer" | "amend" | "cancel"
  ok       bool
  receipt  Receipt?
  error    Error?

Receipt
  ticket_id  Id
  revision   u64          Rises on amend and cancel.
  state      TicketState
  seq        u64

TicketUpdate
  # One step of progress.
  ticket_id  Id
  revision   u64
  seq        u64          Strictly rising; reconnect via `ticket.update` + after_seq.
  state      TicketState
  summary    str          One or two plain sentences Face can say aloud.
  question   Question?    Present only when state is `needs_input`.

Question
  id      Id
  prompt  str

TicketResult
  # The terminal report, or a question snapshot.
  ticket_id  Id
  revision   u64
  seq        u64
  state      "done" | "failed" | "abandoned" | "needs_input"
  summary    str
  candidate  Candidate?                      Present only when done.
  gates      [GateReport]?                   Nonempty shared promotion report array, narrowed
                                             to /code tree hashes. Present only when done.
  question   Question?
  error      Error?                          Present when failed or abandoned.

Candidate
  # The patch: what is applied to the target coglet through its manage port.
  revision       TreeHash  The signed, built policy tree. Never a branch name or Git commit.
  signature_ref  str
```

`TreeHash` is exactly 64 lowercase hex characters under ADR-0031/ABI hashing,
restricted to `/code`. Gate reports bind `candidate.revision` and the original
non-null `target.base`. The former draft `candidate.commit` and 40-character bases
are not aliases. Source commits, source trees, built policy trees and full ABI
state hashes are different identities; the trusted build service establishes
their mapping. The frozen promotion record is unchanged: the ADR-0031 trusted-local
embedding binds built-tree reports to signed patches, never relabels a tree hash
as a legacy Git candidate. Factory completion is not approval or deployment. The
optimizer still needs current independent authority, all policy gates, any required
human attestation and native probation/rollback.

### Factory adapter: `worker.control`

The adapter wraps a real scheduler (Hermes Kanban first). One `job` is one
attempt at one ticket revision.

```idl
-- actions, coglet to adapter

WorkerDispatch
  # `worker.dispatch`. Succeeds when the scheduler has queued the job.
  job         Id
  ticket_id   Id
  revision    u64
  brief       str           The goal, acceptance criteria and context references, as text.
  edit_paths  [str]
  budget      TicketBudget

WorkerCancel
  # `worker.cancel`. Succeeds when the job is confirmed stopped.
  job  Id

-- events, adapter to coglet

WorkerProgress
  job      Id
  phase    "planning" | "building" | "gate_running"
  summary  str

WorkerQuestion
  job       Id
  question  Question

WorkerDone
  job        Id
  status     "done" | "failed" | "cancelled"
  candidate  Candidate?
  gates      [GateReport]?
  error      Error?
```

## OptimizerCoglet

The optimization half of a hub. A hub separates optimization into two speeds so
fast context/routing updates never wait on a full code-factory build:

1. **Journalist (fast context & memory optimizer)** — watches grant-scoped,
   auto-logged hub routing summaries and hub memory, synthesizes hub-wide
   context ("truths now"), and updates hub memory / routing-table context in
   seconds without filing a Factory ticket.
2. **Code Optimizer (`OptimizerCoglet` below)** — watches how its hub's router
   routes and decides, receives forwarded feature requests that need new
   capabilities, **files tickets with the factory**, and **applies (or rolls
   back) the resulting signed `/code` patches** to the router's policy and any
   other coglets it is granted. It reads through the manage port, files ordinary
   tickets, and sends `FeatureUpdate` notices when shipped.

### `OptimizerCoglet`

```idl
OptimizerCoglet
  subscribes  (nothing)
  needs       llm.complete, feature.update, ticket.submit, ticket.answer, ticket.amend,
              ticket.cancel, ticket.update, ticket.result, memory.write, memory.query
  owns        (nothing)

  provides  feature.request     FeatureRequest  addressed
            Receive feature requests forwarded by the router; file a ticket with the factory.
  provides  memory.result       MemoryResult    addressed
  provides  ticket.receipt      TicketReceipt   addressed
  provides  ticket.update       TicketUpdate    addressed
            Pass progress on via FeatureUpdate.
  provides  ticket.result       TicketResult    addressed
            On `done`, apply the candidate through the target coglet's manage port (with probation
            and rollback), then send a FeatureUpdate.
  calls     feature.update      FeatureUpdate   addressed
  calls     ticket.submit       TicketSubmit    bound
  calls     ticket.answer       TicketAnswer    bound
  calls     ticket.amend        TicketAmend     bound
  calls     ticket.cancel       TicketCancel    bound
  calls     ticket.update       TicketSubscribe bound
  calls     ticket.result       TicketRead      bound
  calls     memory.write        MemoryWrite     bound
  calls     memory.query        MemoryQuery     bound
```

It uses the manage port's `tail_log` and `read_state` on its hub's router, and
`patch` on the coglets it is granted.

## MemoryCoglet

A **Memory** coglet (dereference and lookup — distinct from a query-compiling
`Database` such as `spec/capabilities/database.md`) holding the hub's and
cogent's shared context: what it has learned about the user, the apps, and what
has worked, kept lookup-ready for every granted coglet. Each coglet still keeps
its own working state in its own isolated `/data` files; this is what is shared.
In addition to explicit `memory.write` calls, a hub's router can **auto-log**
grant-scoped routing envelopes/summaries into hub memory so the **Journalist**
and **Code Optimizer** observe live activity without requiring every coglet to
log manually. Version 0 matches on tags and keywords and uses no model.

### `MemoryCoglet`

```idl
MemoryCoglet
  subscribes  (nothing)
  needs       memory.result
  owns        (nothing)

  provides  memory.write        MemoryWrite     bound
            Store one note. Repeating the same writer and record id changes nothing.
  provides  memory.query        MemoryQuery     bound
            Find matching notes and answer with `memory.result`.
  calls     memory.result       MemoryResult    addressed
```

### Memory types

```idl
Tag = str /^[a-z0-9_-]{1,32}$/

MemoryWrite
  record      Id                    Chosen by the writer.
  text        str 1..4096 chars
  tags        [Tag] up to 16 items
  supersedes  Id?                   An older record of the same writer that this one replaces.

MemoryQuery
  query  Id                    Echoed in the result.
  text   str up to 1024 chars  Keywords. Empty means match on tags alone.
  tags   [Tag] up to 16 items  A note must carry all of these.
  limit  int 1..16

MemoryResult
  to         CogletId
  query      Id
  records    [MemoryRecord]  Newest first. Superseded notes are left out.
  truncated  bool            True if more notes matched than `limit`.

MemoryRecord
  record      Id
  text        str
  tags        [Tag]
  writer      CogletId  The caller that wrote it, as checked by its runtime.
  written_at  u64       The memory coglet's logical time when it was stored.
```

## RouterCoglet

The heart of a hub. It combines **Address Routing** (resolving `cog://`
hierarchical addresses and `CogletId`s across local coglets and peered hubs,
installing coglets, and carrying manage operations such as `patch`) with
**Content Routing** (the cogent's **fast loop** and **attention**,
[ADR-0040](../adr/0040-hubs-and-coglets-on-unforged.md)). It answers what
present coglets send, takes feature requests from Face, checks memory, forwards
requests requiring new capabilities to its hub's **optimizer**, optionally
auto-logs grant-scoped routing summaries into hub memory for the **Journalist**,
and tells Face. It holds presence: it decides where the cogent is present,
holds what absent coglets send until their check-in, and reads those check-ins
([ADR-0036](../adr/0036-distributed-cogent-and-presence.md)).

There are several router implementations, from a table of rules on a small
device to a model-driven router on a hosted runtime. They provide the same
messages, so one can replace another by patch.

### `RouterCoglet`

```idl
RouterCoglet
  subscribes  presence.changed
  needs       llm.complete, deliver, install, feature.request, feature.update,
              memory.write, memory.query, presence.get, presence.set
  owns        (nothing)

  provides  feature.request     FeatureRequest  bound
            Ask memory. If a new capability is needed, forward to the hub's optimizer.
  calls     feature.request     FeatureRequest  addressed
            Forward to the hub's optimizer to file a factory ticket.
  calls     feature.update      FeatureUpdate   addressed
  provides  memory.result       MemoryResult    addressed
  calls     memory.write        MemoryWrite     bound
  calls     memory.query        MemoryQuery     bound
  provides  presence.request    PresenceRequest addressed
            An absent coglet asks for attention. Decide whether to make it present.
  provides  presence.check_in   CheckIn         addressed
            What an absent coglet held for the cogent. Answer, manage it, or move on.
  calls     presence.get        (none)          bound
            Read the current presence and its revision before changing it.
  calls     presence.set        PresenceChange  bound
```

The router carries manage-port `patch` operations issued by the optimizer (and
never files factory tickets or initiates policy patches on its own).

It is a coglet like the others: it has a policy, memory and a
manage port, so it can be patched and watched the same way. What passes
between it and a runtime is listed under
[Runtime and router](coglets-and-runtime.md#runtime-and-router).

Messages between two coglets on the same runtime go through that runtime's own
router too, as an in-process hop; the runtime checks the grant first.

# ADR-0059: Typed grounding-answer path from the user's surface to the App Coglet

- Status: Proposed
- Date: 2026-12-22
- Authors: Coglet contributors
- Related PR: this ADR's review PR (decision request; no implementation)
- Supersedes / superseded by: none

## Context

Face can ask a grounding question but nothing carries the reply back.

- Face publishes the question as `face.hud`, `face.deck`, `face.chat`
  ([projection.rs:189-194](../../coglets/face/src/projection.rs)) and
  `speech.speak_chunk` ([projection.rs:476-492](../../coglets/face/src/projection.rs)).
  `face.deck.grounding` already holds the state, request ID and slot
  ([projection.rs:186-188](../../coglets/face/src/projection.rs)).
- The pinned App resolves a slot with a `grounded` report carrying
  `answer: {slot_name, value}` ([grounding.rs:3-6](../../coglets/face/src/grounding.rs),
  [Face README:176-179](../../coglets/face/README.md)). Nothing says how the App
  learns the value. "Speech text cannot resolve a slot."
- When projecting, a final transcript is not forwarded
  ([lib.rs:654-658](../../coglets/face/src/lib.rs)). Projection reads no answer
  event ([projection.rs:289-299](../../coglets/face/src/projection.rs)). The only
  app-bound action, `intent.request`
  ([work.rs:442](../../coglets/face/src/work.rs)), starts from a provider's
  `speech.work_intent` and has closed kinds with no slot fields
  ([intent.cddl:14-16](../../spec/messages/intent.cddl)).

A new guest observation needs an ADR
([bindings.md:38-39](../../spec/capabilities/bindings.md)). This record chooses
where the answer originates and how it travels. It installs nothing.

The answer is `{request, slot_name, value}`: the 32-hex grounding request ID, the
pending slot's name, and a text (at most 64 bytes), signed 64-bit integer or
boolean value. It originates from an explicit user control on the surface that
rendered `face.deck.grounding`, never from a transcript, model or provider.

## Decision

Proposed: **option A, the user's surface delivers the answer directly to the App
Coglet**, first only where that surface can already deliver events to the App's
runtime.

### Option A: surface to App (recommended)

The surface emits an event such as `grounding.answer` with the payload above. A
digest-pinned extension catalog declares it
([catalog contract:111-126](../../crates/coglet-runtime/trusted-extension-catalog.md);
`grounding` is not a [reserved namespace](../../crates/coglet-runtime/src/trusted_catalog.rs)).
The App subscribes and holds the grant. The runtime already checks the source and
grant epoch, schema, grant lease and source sequence
([surface_events.rs:135-175](../../crates/coglet-runtime/src/execution/surface_events.rs)).
A trusted in-process host can use `deliver_event` instead
([catalog contract:214-232](../../crates/coglet-runtime/trusted-extension-catalog.md)).
The App validates, then sends its ordinary `grounded` report with `answer`; Face
checks it again ([grounding.rs:117-136](../../coglets/face/src/grounding.rs)).

- **Changes:** no `spec/`, router wire, ABI or Face change. It needs the catalog
  and its positive and negative fixtures, the App subscription and grant, a
  surface control, and a surface link bound to the App's runtime.
- **Addressing:** `face.deck.grounding` names no App. The installation must map
  the Face surface to one App, matching Face's pinned `mission_source`.
- **Limit:** it does not reach an App hosted on another device (see below).

### Option B: surface to Face to App

The surface sends an answer event to Face. Face compares it with the focused
request and pending slot, then emits a new action that a host turns into an App
event.

- **Benefit:** Face can refuse an answer for a request that lost focus, and the
  surface needs no link to the App.
- **Changes:** a catalog for both the event and the forwarding action; a Face
  guest change (event handling, validation, forwarding, replay state); manifest
  grants; and a host component that routes the action to the App. Guests have no
  direct coglet-to-coglet path
  ([hub protocol:653-655](../../spec/hub-protocol.md)), and no installed
  component was found that performs this mapping.
- **Reusing Work instead:** `intent.request` needs a changed closed union and
  fixtures under `spec/`. An
  [ADR-0052](0052-extensible-work-intent-catalogs.md) kind avoids that, but still
  needs a `turn`, `call` and `epoch` that a typed answer does not have, plus
  WorkLink registration, and its report is not Face's mission report.

Rejected for now: it adds a second validator and custodian of the value without
removing the App's checks, and needs a forwarding path that does not exist.

### App on another device: not covered by either option

Only the device registered for a coglet may relay for it
([hub protocol:88-89](../../spec/hub-protocol.md)). The device-to-router methods
include `hub.events` but no general action relay
([hub protocol:107-123](../../spec/hub-protocol.md)), and `hub.events` carries no
foreign coglet events ([hub protocol:626-635](../../spec/hub-protocol.md)). So a
user device cannot, through these frozen methods, address an answer to a remote
App. A trusted router could append it with `hub.inbox` under the original source
([hub protocol:687-689](../../spec/hub-protocol.md)), but how the user's answer
authenticates to that router is undefined. That needs its own ADR, and probably a
router wire change with schemas and fixtures.

## Stale and unoffered answers

The App is authoritative in both options, because it owns the pending slot. It
must leave its state unchanged unless all of these hold:

1. `request` equals a request it still considers pending.
2. `slot_name` equals that request's open slot.
3. `value` matches `expected_type` and, when candidates exist, is one of them.
4. The source is the pinned answering surface.

The first valid answer closes the slot; a later or repeated one does nothing.
Source sequence numbers increase per source
([conventions:75-76](../../spec/conventions.md)). Cancellation, completion and
replacement by a new request close the old request.

Two gaps follow from option A:

- **Focus change.** Face drops the old report when focus changes
  ([projection.rs:359-364](../../coglets/face/src/projection.rs)), but the App is
  not told. An answer in flight can still resolve the old request. This is
  accepted: losing focus is not cancellation. An App that needs otherwise must
  receive an explicit cancellation.
- **No rejection feedback.** An invalid answer produces no new prompt, and Face
  ignores an identical repeated report
  ([projection.rs:411-413](../../coglets/face/src/projection.rs)). The surface
  keeps the question shown. An explicit rejection message is not part of this
  proposal.

## Authority: who may answer

- Only the surface identity the installation pins for this App, holding the
  current event grant. Grants are per coglet and operation, with expiry
  ([surface protocol:90-97](../../spec/surface-protocol.md)). A claimed identity
  is not authentication ([surface protocol:18](../../spec/surface-protocol.md)).
- This authenticates a surface binding, **not a person**. Anyone who can use that
  surface can answer. A shared room, or an answer restricted to the room owner,
  needs separate identity work; room names are not credentials.
- Face, speech provider, model, background reports and other coglets may not
  originate an answer. A trusted host using `deliver_event` must emit only on a
  real user action.
- An answer fills one slot. It grants no capability and does not approve an
  effect; existing execution and disclosure grants still apply.
- The value is recorded in the App's journal like any event. Do not use this path
  for credentials or other secrets.

## Alternatives

Option B and the Work reuse are above. Also rejected: parsing the spoken or typed
chat reply, which guesses a typed value from prose and contradicts the Face
contract; and injecting the answer straight into an App in a test, which proves
no user path.

## Consequences

Option A is additive and opt-in. Existing WALs keep their catalog pin, so adding
the catalog needs a new WAL
([catalog contract:94-97](../../crates/coglet-runtime/trusted-extension-catalog.md)).
Removing the grant and subscription stops new answers. Remote Apps stay
unsupported until a later ADR. The App to Face return leg is unchanged and still
needs the deployment's report mapping
([Face README:188-191](../../coglets/face/README.md)).

## Verification

None in this PR. After acceptance, the reference App round-trip test must deliver
`grounding.answer` through the runtime's event admission, not call the App
directly, and feed the App's emitted report to Face. It covers: grounded with
zero extra turns; missing and ambiguous with one prompt and resume; wrong
request, slot, type or candidate; duplicate answer; wrong source; missing or
expired grant. Catalog positive and negative fixtures accompany it. Such a test
does not qualify a real surface control or a remote App.

## Approval

Pending. Needed from the reviewer: accept option A with its co-located limit, or
choose option B, or require remote Apps in the first version.

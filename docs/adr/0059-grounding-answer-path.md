# ADR-0059: Typed grounding-answer path from the user's surface to the App Coglet

- Status: Accepted (option A)
- Date: 2026-12-22
- Authors: Coglet contributors
- Related PR: [#1417](https://github.com/softmax-universe/coglet/pull/1417) (decision request)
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
boolean value. A text value must also pass Face's text rule (see below). It originates from an explicit user control on the surface that
rendered `face.deck.grounding`, never from a transcript, model or provider.

## Decision

Accepted: **option A, the user's surface delivers the answer directly to the App
Coglet**, first only where that surface can already deliver events to the App's
runtime.

### Option A: surface to App (accepted)

The surface emits an event such as `grounding.answer` with the payload above. A
digest-pinned extension catalog declares it
([catalog contract:111-126](../../crates/coglet-runtime/trusted-extension-catalog.md);
`grounding` is not a [reserved namespace](../../crates/coglet-extension-catalog/src/trusted_catalog.rs)).
The App subscribes and holds the grant. The runtime already checks the source and
grant epoch, schema, grant lease and source sequence
([surface_events.rs:135-175](../../crates/coglet-runtime/src/execution/surface_events.rs)).
This surface-session admission is the proposed path. A trusted in-process host
has a different one, `deliver_event`, with its own source identity and fewer
checks (see Authority); the two are not interchangeable.
The App validates, then sends its ordinary `grounded` report with `answer`; Face
checks it again ([grounding.rs:117-136](../../coglets/face/src/grounding.rs)).

- **Changes:** no `spec/`, router wire, ABI or Face change. It needs the catalog
  and its positive and negative fixtures, the App subscription and grant, a
  surface control, and a surface link bound to the App's runtime.
- **Addressing:** `face.deck.grounding` names no App. The installation must map
  the Face surface to one App, matching Face's pinned `mission_source`.
- **Limit:** it does not reach an App hosted on another device (see below).
- **Prerequisite, the return route:** the App's `grounded` report must reach Face
  as `intent.report` from `mission_source`, through Face's inbox or a trusted-host
  event ([Face README:150-156](../../coglets/face/README.md)). Guests cannot send
  it to each other directly
  ([hub protocol:653-655](../../spec/hub-protocol.md)), and no installed
  component was found that provides this route; only Face's own tests and fixtures
  exercise it. A hosted App also needs the action it emits to be in its catalog,
  or `take_dispatches` rejects it
  ([catalog contract:244-248](../../crates/coglet-runtime/trusted-extension-catalog.md)).
  `intent.report` is not a built-in operation
  ([bindings.json](../../spec/capabilities/bindings.json)) and `intent` is not a
  reserved namespace, so a product catalog may declare `intent.report` as an
  action carrying Face's mission report. It cannot do so where the
  [ADR-0051](0051-face-authorized-work-handoff.md)
  [intent catalog](../../spec/catalogs/intent.catalog.v2.json) is also installed:
  that declares `intent.report` as an event with the Work report shape, not
  Face's, and a composed set rejects a duplicate operation name
  ([trusted_catalog.rs:144-148](../../crates/coglet-extension-catalog/src/trusted_catalog.rs)).
  There the App must use another action name. With either name a host must still
  turn the dispatched action into an `intent.report` event for Face from
  `mission_source`, because an emitted action does not reach another coglet by
  itself. Option B needs the same return route.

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

Rejected: it adds a second validator and custodian of the value without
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
3. `value` matches `expected_type` and, when candidates exist, is one of them. A
   text value also passes Face's text rule.
4. The source is the one identity the App pins for its admission path (see
   Authority).

**Face's text rule is part of the answer contract.** Face drops a report whose
text answer is blank, exceeds 64 bytes, contains a control character, or is
changed by `face_prose`
([grounding.rs:58-65](../../coglets/face/src/grounding.rs),
[lib.rs:705-725](../../sdk/fast-loop/src/lib.rs)). That excludes leading,
trailing or repeated whitespace; any of ``_ ` / \ { } < > [ ]``; a colon inside a
word (`10:30`, a URL); and letter, dot, letter (`example.com`, `notes.txt`). These
can be ordinary replies to a `missing` text slot. The App must apply the whole
rule before it closes the slot, without rewriting the value, and leave the slot
open if it fails. If the App closed the slot first, Face would drop the report
with `answer`, and also a later one without it because its slot is still pending
([grounding.rs:119-131](../../coglets/face/src/grounding.rs)). A surface control
should apply the same rule so the user can correct the text, but the App's check
decides. Supporting such values needs a Face change, which this proposal does not
include.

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
- **Resolution after a focus change.** Face discards a report while focus is
  elsewhere (another mission or request;
  [projection.rs:370-392](../../coglets/face/src/projection.rs)). If focus has
  returned, the pending report is gone
  ([projection.rs:359-364](../../coglets/face/src/projection.rs)), and Face
  rejects a `grounded` report that carries `answer` when it holds no matching
  slot or identical report
  ([grounding.rs:119-131](../../coglets/face/src/grounding.rs)). The App is not
  told about focus and has closed the slot, so repeating that report never
  succeeds. Required App behavior: emit the resolving report with `answer`, then
  immediately a second report, with a higher sequence number, that is
  `grounded` without `answer`; omit `answer` from every later report for the
  request. With focus unchanged Face accepts both, provided the answer passed
  rules 1-4 and neither report has status `needs_help`
  ([projection.rs:393-399](../../coglets/face/src/projection.rs)). After a focus round trip it
  rejects the first and accepts the second. While focus is still elsewhere it
  rejects both, and shows the resolution only if the App reports again after
  focus returns. This needs no Face change and comes from reading the code, not
  from running it.
- **No rejection feedback.** An invalid answer produces no new prompt, and Face
  ignores an identical repeated report
  ([projection.rs:411-413](../../coglets/face/src/projection.rs)). The surface
  keeps the question shown. An explicit rejection message is not part of this
  proposal.

## Authority: who may answer

An installation picks one admission path, and the App pins that path's source.

- **Surface session (proposed).** The App pins the ID of the surface that renders
  its question. The runtime requires the event source to be the session's surface
  at its current grant epoch, holding an event lease for this coglet and
  operation
  ([surface_events.rs:135-154](../../crates/coglet-runtime/src/execution/surface_events.rs)).
  Grants are per coglet and operation, with expiry
  ([surface protocol:90-97](../../spec/surface-protocol.md)). A claimed identity
  is not authentication ([surface protocol:18](../../spec/surface-protocol.md)).
- **Hosted `deliver_event`.** The only admitted source is derived from the App's
  coglet ID (`surface:` + SHA-256 of `coglet-hosted-surface-v1:<coglet>`), and a
  real surface cannot be bound to it
  ([hosted.rs:43-57](../../crates/coglet-runtime/src/execution/hosted.rs),
  [catalog contract:253-258](../../crates/coglet-runtime/trusted-extension-catalog.md)).
  Admission checks the catalog operation, subscription, payload and source
  sequence
  ([hosted.rs:98-148](../../crates/coglet-runtime/src/execution/hosted.rs)), but
  no surface session, grant epoch or lease. So the App pins the hosted identity,
  which does not say which surface was used, and the host alone ensures that a
  real user action on the surface that rendered the question caused the event.

On either path:

- Neither path authenticates **a person**; the surface path authenticates a
  surface binding. Anyone who can use the answering surface can answer. A shared room, or an answer restricted to the room owner,
  needs separate identity work; room names are not credentials.
- Face, speech provider, model, background reports and other coglets may not
  originate an answer.
- An answer fills one slot. It grants no capability and does not approve an
  effect; existing execution and disclosure grants still apply.
- The value is recorded in the App's journal like any event, **and Face stores and
  republishes it**. The resolving report carries `answer`, so it is part of Face's
  input. When Face accepts it, Face keeps it in projection state and writes it to
  `face.deck.grounding` and `/data/face-projection.json`
  ([projection.rs:186-195](../../coglets/face/src/projection.rs)). Everyone who can
  see a surface that receives `face.deck` may see it, including people other than
  the one who answered. The second report without `answer` replaces the latest
  snapshot but retracts no earlier emit or record. Do not use this path for
  credentials or other secrets, or for a value that not every viewer of the deck
  may see, as in a shared room. Face cannot resolve a pending slot without
  `answer`, so keeping the value private needs a Face change, which this proposal
  does not include.

## Alternatives

Option B and the Work reuse are above. Also rejected: parsing the spoken or typed
chat reply, which guesses a typed value from prose and contradicts the Face
contract; and injecting the answer straight into an App in a test, which proves
no user path.

## Consequences

Option A is additive and opt-in. Existing WALs keep their catalog pin, so adding
the catalog needs a new WAL
([catalog contract:94-97](../../crates/coglet-runtime/trusted-extension-catalog.md)).
Removing the subscription stops new answers on either path; on the surface path,
so does removing the grant. Remote Apps stay
unsupported until a later ADR. The App to Face report format is unchanged, but
the deployment must provide the return route described under Option A
([Face README:150-156](../../coglets/face/README.md)).

## Verification

The reference App round-trip test must deliver
`grounding.answer` through surface-session admission, not call the App or
`deliver_event` directly, and feed the App's emitted reports to Face. It covers: grounded with
zero extra turns; missing and ambiguous with one prompt and resume; wrong
request, slot, type or candidate; text that fails Face's rule (`10:30`,
`notes.txt`, `a_b`, a trailing space, an empty string), which must leave the slot
open with no `grounded` report; duplicate answer; wrong source; missing or
expired grant; unchanged focus, where Face must accept both reports; and focus
moved away and back before the resolution, where Face must reject the report with
`answer` and accept the one without. A host that uses
`deliver_event` needs its own tests: any source but the hosted identity is
refused at admission, grant cases do not apply, and the host emits only on a user
action. Catalog positive and negative fixtures accompany it. Such a test
does not qualify a real surface control, the App-to-Face return route (the test
hands the reports to Face itself) or a remote App.

## Approval

Accepted by David on card ask-fa563f774a1b49abace2a7e5d1fafd99: option A, with
its same-device limit and with Face republishing the answer value on `face.deck`.
Remote Apps are not required in the first version.

The [`grounding` catalog](../../coglets/face/catalogs/grounding.catalog.v1.json)
declares the `grounding.answer` event and names the App's report action
`grounding.report`, so it composes with the intent catalog.
[`grounding_answer.rs`](../../crates/coglet-runtime/tests/grounding_answer.rs)
covers the list under Verification on the surface path, with a native reference
App and, with `native-engine`, the
[Wasm reference App](../../coglets/grounding-app/README.md). No surface control
or App-to-Face return route exists yet.

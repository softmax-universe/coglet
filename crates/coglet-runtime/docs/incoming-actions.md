# Incoming router actions

The `DeviceHandler` `hub.actions` entry point admits incoming router actions
separately from guest-emitted ABI actions. The frozen
[router contract](../../../spec/hub-protocol.md#event-and-action-relay) remains the
wire authority; this document describes the runtime implementation, not a new
protocol or a qualification waiver.

## Custody

- Original router, target, actor/ticket, method grant and delegation authorization
  precede admission. Local configured operation/resource grants and the kill
  switch remain independent requirements.
- `receiver.incoming_actions` retains the original request, authority generations,
  adapter dispatch metadata, actual adapter acceptance and a mutation-receipt
  projection in the existing runtime WAL. These are not guest ABI emissions.
  Outer-ID aliases retain their canonical operation without another dispatch.
- Adapter preparation and socket publication both acquire Authority before the
  coordinator. They recheck the original scope/generations and current local
  adapter grant/resource ownership. The translated act envelope is committed
  before transport exposure. An action deadline also bounds the socket writer.
- `accepted=true` is returned only after the authenticated adapter's common
  acceptance has committed. While waiting, the RPC holds neither Authority nor
  the coordinator mutex. Losing the RPC response does not erase durable custody.
- Duplicate original intent returns the retained acceptance. Changed method,
  target, action, actor or ticket conflicts. Timeout is not effect intent.
  Expired-before-dispatch requests retain the existing negative
  `deadline_exceeded` acceptance and produce no action outcome.
- The receiver ledger has a combined lifetime limit of 4096 operations, including
  aliases. Live incoming actions additionally have a 256-request / 4 MiB encoded
  request bound. Old IDs are not evicted to admit new effects.
- The adapter's terminal common outcome is retained with a caller-scoped
  `hub.receipt` projection: queued before a terminal, applied on success, failed
  on failure/expiry, cancelled on cancellation. The applied step is the current
  last committed runtime step, not evidence of a guest emission or new guest step.
- A separate durable event cursor relays common outcomes through `hub.events`.
  The common payload/correlation is preserved; the outer event is attributed to
  the registered coglet with its own reserved runtime sequence, not to a local
  surface identity. Acknowledgement advances only the exact retained batch.
  Lost replies retain the original offset and event for retry.
- Prepared actions are never automatically sent again. Unresolved prepared
  custody after restart or deadline becomes failed/unavailable with explicit
  unknown-effect details. An already-observed positive acceptance is historical
  evidence, not physical success. Without an observed acceptance, no positive
  acceptance or common outcome is invented. A known positive acceptance permits
  an explicit failed/unknown-effect outcome. There is no exactly-once physical
  effect guarantee.

Browser-joined and single-owner extension operations remain refused here; generic
router action authority does not replace their separate private execution and
publication custody.

## Public integration seams

Production hosts use `DeviceConfig.adapter` or `DeviceHandler::new_with_adapters`
for the existing UID-authenticated adapter listeners. Embedded test hosts can
attach a finite `socket::SurfaceListener` to the same coordinator returned by
`DeviceHandler::share_service`; this does not mint router or adapter authority.

`DeviceHandler::relay_action_outcomes_once` drives at most one retained event per
target over its already-enrolled pinned device `Session`. The production
`cogletd --router-service` loop drives this while serving. The router still must
have the original admitted action and the independently authorized event relay;
a raw action request does not fabricate router-side admission.

`RuntimeService::incoming_action_outcome` is a trusted-local metadata observation,
not a new remote method or a private export permission.

## Qualification boundaries

`tests/support/incoming_action_adapter.rs` uses the actual DeviceHandler over
real encrypted iroh and a real UID-authenticated finite socket adapter. Its
reference and mock listener variants use the production router policies. The
fixture adapter explicitly supplies acceptance and outcome; no hub reply is
synthesized. Reopening the original WAL tests handler restart custody, not a
whole-daemon SIGKILL or a physical device effect.

Named tests are:

- `incoming_action_real_adapter_accept_outcome_replay_conflict_restart`
- `incoming_action_reference_listener_accept_outcome_replay_conflict_restart`
- `incoming_action_expiry_before_adapter_on_both_listeners`
- `incoming_action_unknown_effect_restart_on_both_listeners`
- Existing `receiver_action_expired_is_retained_without_dispatch_or_outcome`

These tests do not by themselves qualify the complete all-method router matrix,
private actions, production adapter bind/start supervision, event-relay delivery,
pressure admission, publication races, or a whole-process crash. Those require
separate named execution before claiming this implementation fully qualified.
Exact-head review and the required CI/merge-queue gates remain mandatory.

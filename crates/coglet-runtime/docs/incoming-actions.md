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
  before transport exposure. The earlier of the action deadline and the mapped
  local adapter grant expiry bounds the final socket writer, including time
  waiting for output-publication custody.
- The final writer rechecks the trusted router grant, actor/ticket scope and
  delegation clock, plus the configured kill file, after acquiring publication
  custody. SQL/coordinator guards remain held; no authority lock is reacquired
  inside the output gate. A per-action refusal leaves unrelated owners' output
  lease state unchanged.
- `accepted=true` is returned only after the authenticated adapter's common
  acceptance has committed. While waiting, the RPC holds neither Authority nor
  the coordinator mutex. Losing the RPC response does not erase durable custody.
- Duplicate original intent returns the retained acceptance. Changed method,
  target, action, actor or ticket conflicts. Timeout is not effect intent.
  Expired-before-dispatch requests retain the existing negative
  `deadline_exceeded` acceptance and produce no action outcome.
- The receiver ledger has a combined lifetime limit of 4096 operations, including
  aliases. Live incoming actions additionally have a 256-request / 4 MiB encoded
  request bound. A separate 32 MiB bound covers retained action/rejection/alias/
  event state plus worst-case remaining adapter acceptance, outcome and dispatch
  projections. This reserve can refuse admission before the count ceiling (seven
  small unresolved actions fit; an eighth does not). Recovery recomputes the
  pending count/bytes and retained-evidence reserve. Old IDs are never evicted.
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

Queued, unprepared incoming actions can be cancelled in their original actor/
ticket scope, including through a retained outer-ID alias. Stop atomically
cancels undispatched work and permanently fences prepared publication, even
across a later start. Already prepared work cannot claim safe cancellation.

A guest emission colliding with a receiver-reserved action ID remains an authentic
ABI journal emission, but receives the ordinary runtime action-rejected/conflict
boundary instead of adapter publication. The turn is not left as an unknown
attempt. The converse (guest ID already committed before remote admission)
conflicts before receiver admission.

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
- `incoming_action_device_config_adapter_both_listeners` runs the two positive
  controls in finite, reaped child processes with actual `DeviceConfig.adapter`
  bind/start. These children do not pretend dropping a handler shuts down the
  process-lifetime listener; handler reopen is covered by the finite-listener tests.
- `incoming_action_kernel_dispatch_and_durable_relay_both_listeners` uses the
  production Kernel prepare/dispatch path and signed registration, then real
  hub.events delivery. Its delivery/ACK crash cut deliberately commits the exact
  original batch at the router without advancing the runtime cursor; reopening
  the runtime retries the identical offset/bytes without a second terminal audit.
- `incoming_action_cancel_and_stop_do_not_release_old_work_both_listeners`
- `incoming_action_expired_alias_binds_outer_intent_both_listeners`
- `incoming_action_reserved_evidence_pressure_is_pre_effect_both_listeners`
- `incoming_action_queued_authority_and_kill_revocation_before_adapter_both_listeners`
- Existing `receiver_action_expired_is_retained_without_dispatch_or_outcome`

Component controls separately exercise recovered pending count/bytes, lifetime
capacity and bidirectional guest-ID collision/reopen. They are not physical
adapter proof. `incoming_action_browser_fence_rechecked_at_prepare_and_publication`
injects a later browser-code ownership transition and verifies queued preparation
and already-prepared generic publication both refuse; it does not qualify the
signed code-install producer.
`incoming_action_local_grant_expiry_fences_a_prepared_publication_wait`
prepares a real translated frame, holds the actual output-publication mutex past
the earlier local-grant cutoff, then verifies zero bytes from the final socket
writer. This is a component final-writer proof, not a full router race matrix.
`receiver_action_writer_tests.rs` separately holds real output-publication custody
with the production incoming driver and signed Authority rows: grant, scope and
delegation expiry, and a kill-file latch during the wait each expose zero bytes;
the unchanged-authority control publishes. The trusted clock advances at a
deterministic barrier, not by waiting for wall-time leases.
These tests do not qualify the complete all-method router matrix,
private actions, every final-writer interleaving or whole-daemon SIGKILL recovery.
Exact-head independent review and required CI/merge-queue gates remain mandatory.

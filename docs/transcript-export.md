# Opt-in transcript export

This is a lossy observation seam, not an action channel or a durable delivery queue.
No public-ask path, enqueue override or new wire method is introduced.

## Required invariants

- Default off. Only trusted-local router-service configuration selects one exact
  Surface source, local receiver target and dedicated hub ingress target.
- Ordinary Surface negotiation, catalog validation, current grant/epoch,
  sequence checking and local WAL commit precede export. Rejected events do not export.
- Only `babybear.transcript_turn` is eligible. The projection reconstructs bounded
  heard-user text/alignment, turn/device identity, verified speaker fields and
  timing. `heard_reply` is always null. Health, mail, location, result and arbitrary
  nested fields are never copied to `hub.events`.
- One in-flight event, no pending queue, no retry and no replay after restart.
  Busy, unavailable and timed-out export is dropped without failing local admission.
  Cursor acquisition plus submission share a one-second deadline, shortened by
  the original Surface grant lifetime. Each future poll checks live Surface
  transport custody, source-retirement revision and the serving guard. Grant/epoch
  replacement and source purge serialize retirement with each nonblocking poll;
  releasing a delayed cursor reply cannot authorize a retired event submission.
  Already transmitted submissions can have committed even if their reply times out;
  the exporter never retries those uncertain observations. Hub enrollment, delegation and exact
  source/kind registration remain authoritative at admission.
- Event source, kind, sequence, logical time and correlation ID remain unchanged.
  A consumer may wrap the retained event in a hub-origin inbox message; it must
  not rewrite the embedded event identity or infer forwarding authority from it.

## Integration API

Optional `cogletd --router-service` JSON member:

```json
{"transcript_export": {
  "source": "surface:<64 lowercase hex>",
  "local_target": "coglet:<installed local receiver>",
  "target": "coglet:<dedicated hub event ingress>"
}}
```

The ingress target must differ from every locally configured managed target.
Provision it at the Kernel with the enrolled device, an exact `hub.events` grant,
its current delegation and an `EventGrant` for the pinned source and
`babybear.transcript_turn`. Keep it event-only. This distinct target is necessary
because frozen `hub.events` cursors are shared per peer/target with the durable
incoming-action outcome relay; transcript drops must not consume that relay's
retained offsets. No authority is provisioned by exporter startup.

Embedded callers use `DeviceHandler::bind_transcript_export(&enrolled_session,
Some(TranscriptExportPin { source, local_target, target }))` and retain the returned
`TranscriptExportGuard` only while serving that connection. The handler must own
and open the local receiver through its ordinary shared-service paths. Dropping
the guard disables new exports and subsequent polls of in-flight requests.

The consumer reads `Kernel::event_deliveries(target)`, applies its independent
pinned hub/router sender policy for `hub.inbox`, and acknowledges with
`Kernel::ack_events` only after its own delivery boundary. Exporter success is
not proof of guest processing. Parent integration owns that consumer and rollout.

## Executable checks

`cargo test --locked -p coglet-runtime --features native-engine --lib transcript_export`

The projection test checks identity preservation, withheld reply/private subtrees
and invalid alignment. The authenticated chain test checks real Surface
catalog/grant admission, real Session-to-Kernel storage, disabled behavior,
single-flight dropping, source spoof refusal and revoked enrollment. Real peer
barriers hold cursor acquisition and submission acknowledgement to verify bounded
owner retirement and local fail-open admission, and hold a cursor across source
epoch replacement to prove that no subsequent submission occurs. It forwards the
stored Kernel event over the retained authenticated reverse Session through real
DeviceHandler `hub.inbox` admission, including original-ID retry, then checks the
exact guest-visible inbox read by a compiled Wasm guest through WASI and emitted
through guest stdout. It also exercises DeviceHandler export binding, wrong-session
and pin refusals, and guard retirement. The signed installation is locally seeded;
this is not automatic consumer, remote installation or live deployment qualification.

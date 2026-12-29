# ADR-0077: Detached mission admission receipt on `speech.work_result`

- Status: Accepted
- Date: 2026-12-29
- Supersedes / superseded by: Amends ADR-0051 (authorized Face work handoff and honest asynchronous reports)

## Context

Under frozen `spec-v0` `speech.work` (`spec/capabilities/speech.md`, ADR-0010), any `speech.barge_in` or new `speech.start` advances `workEpoch` and cancels all pending calls (`work_done(cancelled)`), and `coglets/face/src/work.rs` bounds `timeout_us <= 30_000_000` (30 s). Meanwhile, cloud realtime voice providers (OpenAI Realtime, Gemini Live) require a terminal tool response before cleanly continuing follow-up turns.

ADR-0051 prohibited completing `speech.work_result` with `"started"` on parse or before router admission, and required a single terminal `succeeded`/`failed` result per provider call. That protects against false claims of work admission, but prevents a user from starting a long-running background mission (e.g., an `ask` or `intent.request` that runs for tens of seconds or minutes) and continuing to converse with `FaceCoglet` while the background coglet works.

## Decision

1. **Frozen `spec-v0` `speech.work` and `Session.swift` epoch fencing remain unchanged.** Turn-scoped synchronous work continues to cancel on `speech.start` / `speech.barge_in` and respects the 30 s cap.
2. **Single terminal admission receipt for detached missions.** For router-routed async work (`ask` and `intent.request` in `coglets/face/src/work.rs`), once the router confirms durable admission (`action.outcome(status: "succeeded")`) within the 30 s admission timeout, `FaceCoglet` MAY complete `speech.work_result` **once** with `status: "succeeded"` and `{accepted: true, request: <p.request>}` (where `p.request` is the durable correlation ID).
   - Never emit `succeeded` on parse or before durable router `action.outcome(status: "succeeded")`.
   - Never emit a second `speech.work_result` for the same provider call ID.
   - The payload explicitly reports durable admission (`accepted: true`), never claiming task completion.
3. **Detached binding lifecycle in `coglets/face/src/work.rs`.** On durable admission, `FaceCoglet` moves the binding from `s.pending` into a separate bounded `s.detached: BTreeMap<String, Binding>` map that is exempt from `speech.start` / `speech.barge_in` epoch cancellation and the 30 s admission timer.
   - Explicit user cancellation uses the retained `s.detached` binding to emit `intent.cancel`.
   - Late `intent.catalog.v2.json` `intent.report` events from `c.router_source` match against `s.detached` and are delivered into an active realtime session via the ADR-0022 `interaction.inject_context` extension (distinct from `projection.rs`'s FSF-3 `IntentReport` path from `c.mission_source`).
4. **Admission vs. execution deadline.** `intent.request`'s `deadline` (currently bounded by `<= 30 s`) governs admission for detached work; executors handling detached requests must not expire admitted background execution at the 30 s admission boundary.

## Alternatives

- **Mutating `spec-v0` `speech.work_result` to add non-terminal `"started"` or a `lifecycle` field:** Breaks frozen `spec-v0` `bindings.json` / closed `speech.cddl` schemas and violates ADR-0051's single-terminal-result contract across all SDKs.
- **Disabling `workEpoch` cancellation on `speech.start`:** Breaks bounded turn-scoped tool fencing and leaves provider tool calls dangling across multiple turns.

## Consequences

- Users can kick off background work and keep talking to Face (including barge-ins) without cancelling admitted background missions.
- Unadmitted calls still fail closed or cancel on `speech.start` / `barge_in` / 30 s timeout.
- Generalizing `do` beyond `browser` or adding a `FeatureRequest` tool remains a separate `intent.catalog.v3.json` + SHA-256 pin change.

---
status: in-progress
priority: high
issue: 329
source: softmax-universe/aide-harness
created: 2026-12-02
---

# In-Memory Inference Lease & Universal Per-Call Spend Attribution

- **Tracking issue:** [#329](https://github.com/softmax-universe/coglet/issues/329)
- **Reference repos:** `softmax-universe/aide-harness` (`inference-lease.js`, `trace.js`, `billing-links.js`)

## Problem / Motivation

Hosted and multi-coglet deployments need bounded per-session / per-coglet LLM spend without writing provider API keys to disk, without hammering providers in retry storms on 401/402 failures, and without losing attribution on "hidden" calls like compaction or narrator runs.

## Reference Implementation (`aide-harness`)

- **`inference-lease.js`:**
  - Acquires a spend-capped provider key via `PUT /v2/workspaces/{id}/inference` and holds `{ lease_id, key, expires_at }` **strictly in memory** (never logged or written to disk).
  - Renews the same key in place by moving its spend cap, using a single serialized request/timer chain (never two concurrent lease requests).
  - Detects 401 (auth) and 402 (billing/quota) failures, triggers an out-of-turn renewal attempt, and debounces further decline-triggered requests (`DECLINE_ASK_MS = 3 min`) so a failing loop does not spam the platform.
  - Strips provider billing/key-settings URLs (`hideKeyLinks`) before surfacing errors to agents or users.
- **`trace.js`:**
  - Stamps **every** model call — including compaction and narrator calls that bypass normal agent middleware — with `{ coworld, session, agent }` metadata (`X-OpenRouter-Metadata: enabled`).

## Proposed Design

1. **Host-side Inference Lease Manager:** Implement a single-flight, memory-only lease manager in the Coglet host/provider boundary so Wasm coglets never see raw provider keys.
2. **401/402 Decline Classification & Backoff:** Classify provider errors at the host boundary, debounce re-lease requests, and redact billing URLs before returning structured provider errors to coglets.
3. **Universal Attribution Envelope:** Require every host-dispatched model call (primary coglet turns, compaction, narrator, reflection) to attach `{ cogent_id, coglet_id, session_id, world_id }` attribution metadata.

## Shipped so far

- `crates/coglet-llm/src/inference_lease.rs`: single-flight, memory-only `LeaseManager`, 401/402 debounce (180 s), surfaced errors that drop the provider body, and a mandatory four-label `Attribution` sent as `x-coglet-attribution` by `HttpInferenceTransport`. Tests: `crates/coglet-llm/tests/inference_lease.rs`.
- The optional Hub gateway worker (`crates/coglet-hub/src/gateway_worker.rs`) dispatches through it for its one pinned origin coglet, using `SecretLeaseController` over the token broker.
- `crates/coglet-llm/tests/narrator_boundary.rs`: the compiled narrator guest stages its opt-in compaction `llm.complete` in the real runtime, and `Gateway` dispatches it through `HostProvider` and `LeaseManager` with a fake transport. The dispatched call carries the four labels. On success and 401, where the reply returns to the guest, a canary key is absent from guest linear memory at every host import, the journal, the trace export, the gateway ledger and surfaced errors. The 402 and broker-failure cases return no reply to the guest; they show that only the closed lease error surfaces, without the key.
- `crates/coglet-hub/tests/integration/narrator_gateway.rs`: the compiled narrator's compaction `llm.complete` goes through the `coglet-hub serve` binary, its gateway worker, `HttpInferenceTransport`, a fake `token-broker` and a loopback fake provider, which receives the four labels. The receiver is the real `cogletd` router service, run inside the test process. On a 200, a 401 and a 402 reply, a canary key is absent from the daemon's stdout and stderr, every regular file under the test root (ledgers, stores, WAL, `console.json`, trace exports), the step records and the guest's `/data`. On a 402 the daemon stops, so no `console.json` or trace export written after the call is guaranteed there. A broker failure and the receiver's own output are not covered. This test does not inspect guest linear memory. The default `rust.yml` pull request check does not run it; `rust-core` in `rust-deep.yml` does, for example on a pull request labelled `full-ci`.
- Still open: a spend-cap `LeaseController` (`SecretLeaseController` re-reads the broker key on expiry or decline and cannot renew a lease in place).

## Acceptance Criteria

- [ ] Provider keys exist only in host memory and never appear in traces, logs, exports, or Wasm guest memory.
- [x] Unit tests cover in-place lease renewal, 401/402 decline debouncing, and billing-link redaction.
- [ ] Compaction and narrator calls emit the same structured attribution headers/metadata as primary coglet calls.

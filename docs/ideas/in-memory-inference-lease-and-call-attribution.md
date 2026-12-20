---
status: idea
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

## Acceptance Criteria

- [ ] Provider keys exist only in host memory and never appear in traces, logs, exports, or Wasm guest memory.
- [ ] Unit tests cover in-place lease renewal, 401/402 decline debouncing, and billing-link redaction.
- [ ] Compaction and narrator calls emit the same structured attribution headers/metadata as primary coglet calls.

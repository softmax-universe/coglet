---
status: in-progress
priority: high
issue: 327
source: softmax-universe/aide-sdk
created: 2026-12-02
---

# Adopt `aide-sdk/rust` as a Coglet AIDE 1.0.0 Relay Adapter

- **Tracking issue:** [#327](https://github.com/softmax-universe/coglet/issues/327)
- **Reference repos:** `softmax-universe/aide-sdk` (`rust/`), `softmax-universe/sdk` (`packages/sdk/aide`), `softmax-universe/aide-harness` (`aide/contract.js`, `server.js`)

> **Status, 2026-12-17:** the AIDE 1.0.0 adapter from [PR #806](https://github.com/softmax-universe/coglet/pull/806) has been removed. It had no callers, and Softmax's relay deleted the 1.0.0 endpoints on 2026-12-06 in favour of AIDE 2. A smaller AIDE 2 adapter replaces it in a follow-up; the 1.0.0 design below is kept as history until then.

## Problem / Motivation

Softmax's hosted workspace relay, `@softmax-universe/sdk` frontends, Play/Orbi web apps, and AIDE-enabled Coworlds all converge on the **AIDE 1.0.0** AsyncAPI WebSocket contract. Building a parallel chat/relay protocol for Coglet hubs would duplicate auth, reconnect, and frontend integration work.

`softmax-universe/aide-sdk` already ships a contract-tested **Rust** client (`rust/`) for the AIDE 1.0.0 relay and workspace discovery API.

## Proposed Design

1. **Adapter crate / module:** Add a Coglet host adapter (outbound WebSocket client) that ports the protocol ideas from `aide-sdk/rust` without importing implementation code and speaks the AIDE 1.0.0 subprotocol.
2. **Event mapping:**
   - Inbound AIDE relay messages (user chat, surface events, lifecycle controls) map to typed Coglet router events with explicit capability grants and deterministic `seq` / `correlation_id`.
   - Outbound Coglet actions (`send_message`, `ask_user`, `display_view`, work/task upserts) serialize to AIDE 1.0.0 frames validated against the pinned AsyncAPI schema.
3. **Outbound-only connectivity:** Follow `aide-harness`'s dial-out pattern (one WebSocket for AIDE messages, one for lifecycle control) so a Coglet hub works behind NAT without inbound ports.
4. **Contract pinning:** Pin the AIDE 1.0.0 AsyncAPI schema checksum in CI tests (mirroring `aide-sdk` / `ide-distributions`) so upstream contract drift fails fast.

## What Not to Take

- Do **not** adopt `aide-harness`'s unsandboxed daemon execution or subprocess-per-run `pi` model. The AIDE adapter stays strictly at the host boundary; coglets remain sandboxed Wasm modules with deterministic replay.

## Acceptance Criteria

- [ ] A Coglet hub can dial out to a local/mock AIDE 1.0.0 relay using the Rust adapter and round-trip chat + work record events.
- [ ] All inbound/outbound frames are validated against the pinned AIDE 1.0.0 schema in CI.
- [ ] Frozen trace replay preserves the adapter boundary deterministically without live network access.

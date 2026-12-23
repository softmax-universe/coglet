---
status: shipped
priority: high
issue: 327
source: softmax-universe/aide-sdk
created: 2026-12-02
---

# Adopt `aide-sdk/rust` as a Coglet AIDE 1.0.0 Relay Adapter

- **Tracking issue:** [#327](https://github.com/softmax-universe/coglet/issues/327)
- **Reference repos:** `softmax-universe/aide-sdk` (`rust/`), `softmax-universe/sdk` (`packages/sdk/aide`), `softmax-universe/aide-harness` (`aide/contract.js`, `server.js`)

> **Status, 2026-12-23:** shipped as an AIDE 2 adapter. The AIDE 1.0.0 adapter from
> [PR #806](https://github.com/softmax-universe/coglet/pull/806) was removed: it had no callers, and
> Softmax's relay deleted the 1.0.0 endpoints on 2026-12-06. Its replacement,
> [`surfaces/aide`](../../surfaces/aide/README.md), merged in
> [PR #1227](https://github.com/softmax-universe/coglet/pull/1227). Everything from
> "Problem / Motivation" down describes the superseded 1.0.0 design and is kept as history.

## Evidence & Outcome

`coglet-aide` is a Python process beside `cogletd`, not a port of `aide-sdk/rust`. It dials Softmax's
relay as the workspace's cogent, speaks AIDE 2 there, and speaks the
[adapter protocol](../../spec/surface-protocol.md) to `cogletd`. It only translates: registrations,
threads, subscriptions and repeated requests are the coglet's journaled state. Its operations are
fixed and pinned in [`aide.catalog.v1.json`](../../spec/products/aide/aide.catalog.v1.json).

`uv run --locked pytest` in `surfaces/aide` uses a stand-in relay.
[`check-native.sh`](../../surfaces/aide/check-native.sh) adds the real `cogletd` and a compiled coglet.

Still open: it has not been tested against Softmax's live relay (per PR #1227), and it has no
lifecycle socket, so sleep, wake and the inference lease stay with the workspace harness. See the
[adapter's limits](../../surfaces/aide/README.md#limits).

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

## Acceptance Criteria (superseded AIDE 1.0.0 history)

These were written for the removed 1.0.0 design. They are not ticked and are not open work.

- [ ] A Coglet hub can dial out to a local/mock AIDE 1.0.0 relay using the Rust adapter and round-trip chat + work record events.
- [ ] All inbound/outbound frames are validated against the pinned AIDE 1.0.0 schema in CI.
- [ ] Frozen trace replay preserves the adapter boundary deterministically without live network access.

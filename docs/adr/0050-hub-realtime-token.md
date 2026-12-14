# ADR-0050: Grant-gated `hub.realtime_token` router method

- Status: Accepted (PR #290)
- Date: 2026-12-01
- Authors: Softmax Mac S1 (card t_70d4b42c814d4a58)
- Related PR: https://github.com/softmax-universe/coglet/pull/290 (merged as `4dad6725499c2292b43fe088cff6670a2036791f`)
- Supersedes / superseded by: Supplements ADR-0049 §1 (which says only that the hub/auth service mints the token); no method list change in ADR-0049 itself

## Context

ADR-0049 §1 has `Softmax.app` open an OpenAI Realtime or Gemini Live session with
an ephemeral token minted by the hub, so the provider API key never ships in the
app and never enters a coglet. It does not say how the app asks for that token.
The first S1 draft assumed an unspecified HTTP route on the hub. The router
protocol (`spec/hub-protocol.md`) has no HTTP surface and states that its method
list is the entire method set, so an HTTP route would be a second, unauthenticated
or separately authenticated entry point beside the iroh grant model. The user
(David, 2026-12-01) selected a new framed router method instead.

Constraints: authorization precedes any secret read; the provider key is
host-only (`BrokerSecretStore`); TTL ≤ 600 s; only the ephemeral token crosses to the
app; nothing secret reaches a coglet, audit log or receipt.

## Decision

Add router method `hub.realtime_token` (Router 2.2):

- Device → router, `target: null`, no `context` (like `hub.health`).
- Params `{route: "openai_realtime" | "gemini_live"}`; nothing else is
  request-controlled. Provider, endpoint, model, voice, secret identity and TTL are
  trusted router host policy (`RealtimeTokenConfig`; TTL ≤ 600 s).
- Authorization is the existing exact `(peer, method, null)` grant with expiry and
  generation, checked before the secret is resolved and again before reply.
- Result `hub-realtime-token-result = {route, token, expires_at, model, url}`.
- Not idempotent; never replayed from a saved reply; per-peer 6/min and one in
  flight; ordinary unary scheduling (separate bounded mint workers, never control-class).
- Spec edits: `spec/hub-protocol.md` (new section), `spec/messages/hub/generate.py`
  and its generated `hub.cddl`, `hub.schema.json`, `fixtures/hub/cases.json`, and
  regenerated SDK outputs.

## Alternatives

- **HTTP route on the hub** (S1 draft): rejected by the user; adds a second
  authorization path outside the iroh peer/grant model.
- **Mint inside a coglet**: rejected; the provider key would enter a guest.
- **Reuse `hub.actions`/an adapter capability**: requires a coglet in the
  secret path and relays the token through coglet event logs.
- **Static provider key in the app**: violates ADR-0049 secret isolation.

## Consequences

- Additive: older 2.0/2.1 peers never send it. Delegations cannot name it.
- Security: token is a bearer credential valid ≤ 600 s on the wire to the owner
  device only; it is excluded from audit, receipts and error details.
- Operational: a router needs trusted host realtime policy and `token-broker`
  access; without it the method fails `unavailable`.
- Migration debt: the serving router (`coglet-proto`/`coglet-hub`) still validates
  against the frozen `coglet-types-hub0` snapshot, which cannot carry this method.
  The first implementation overlays an exact local validator for this one method
  until the separate hub/0 → current-types migration lands, then deletes the overlay.

## Verification

Golden fixtures `hub-realtime_token-request`, `hub-realtime-token-result` and
negatives in `spec/fixtures/hub/cases.json`; `codegen/run --check`; hub tests
`crates/coglet-hub/tests/integration/realtime_token.rs` (grant required before any provider
traffic, secret never in reply/audit, rate limit, expiry clamp) over a real iroh
session with a loopback fake provider.

## Approval

Accepted by merged PR #290 (reviewed head `fcd5a370617d0a0d90922185ac636da79f6a7e55`).
Scheduling follows the merged normative `spec/hub-protocol.md`, not the earlier proposal's control-class wording.

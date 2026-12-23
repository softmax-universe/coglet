---
status: idea
priority: high
issue: 658
source: praxis-proxy/policy (praxis-policy v0.8.0, Rust) & rossoctl/cortex
created: 2026-12-11
---

# Embed Praxis Policy Engine (`praxis-policy`) for Session Taint, `observe`/`enforce` rollout, and semantic guardrails

- **Tracking issue:** [#658](https://github.com/softmax-universe/coglet/issues/658)
- **References:**
  - [Praxis Policy Engine (`praxis-proxy/policy`)](https://github.com/praxis-proxy/policy) — Rust crate (`praxis-policy`, Apache-2.0): APL predicates, Session Taint, in-transit redaction, response filtering, RFC 8693 delegation, out-of-band approval (`elicitation-ciba`), signed hash-chained audit events.
  - [Cortex (`rossoctl/cortex`)](https://github.com/rossoctl/cortex) — `observe` vs. `enforce` per-plugin rollout modes, placeholder-to-real credential injection (`static-inject`, `token-exchange-aiac`), and semantic tool-call guardrails (`ibac`, `sparc`).
- **Related ideas:** [Router intercept layer, boundary-durable crash recovery, and zero-NIC hosted egress (Moca)](moca-intercept-recovery-and-egress.md) (#653), [In-memory inference lease & universal per-call spend attribution](in-memory-inference-lease-and-call-attribution.md) (#329).

## Problem / Motivation

`coglet`'s Adapter `grants()` enforce **static capability boundaries** (which coglet may invoke which adapter action), which is a strong foundation. However, static grants alone leave three gaps for real multi-adapter cogents:

1. **No cross-call information-flow control:** If a coglet holds both a private read grant (e.g., email/notes) and an external send grant (e.g., Slack/HTTP/browser), static grants cannot prevent prompt-injected exfiltration of sensitive data read in an earlier step.
2. **Policy rollout friction:** Introducing new Router/Adapter interceptors directly in fail-closed `enforce` mode risks breaking live cogents before false-positive rates are measured.
3. **Build-vs-buy on policy evaluation:** Hand-rolling Cedar/CEL/OPA evaluation, redaction, and signed audit logs in the Router duplicates mature Rust infrastructure.

`praxis-policy` is an Apache-2.0 **Rust** crate (`crates.io`) with opt-in feature flags (`cedar`, `cel`, `opa`, `jwt`, `oauth`, `elicitation-ciba`, `secrets-vault`) and fail-closed startup registration (`PluginFactory`), making it a direct language and architecture match for `coglet-runtime`'s Router boundary.

## Proposed Design

1. **Evaluate embedding `praxis-policy` in-process at the Router / Adapter boundary:**
   - Wire `praxis-policy` (starting with minimal feature flags, no full HTTP proxy server) into the Router's `adapter.act` / `adapter.observe` / `llm.complete` intercept pipeline.
   - Preserve fail-closed startup: any policy referencing an unregistered plugin `kind` fails router boot rather than silently bypassing checks.
2. **Session Taint propagation & in-transit redaction:**
   - Tag sensitive observations returned by Adapters with taint labels; propagate **Session Taint** across subsequent steps and tool calls within a cogent session so tainted data cannot flow into untrusted sink adapters without explicit declassification or out-of-band user approval (`elicitation-ciba`).
   - Support in-transit field redaction and response filtering at the Adapter boundary before observations enter `/data` or `llm.complete`.
3. **Per-interceptor `observe` vs. `enforce` rollout mode (Cortex pattern):**
   - Give every Router interceptor an explicit mode (`observe` | `enforce`). Under `observe`, evaluate deterministic policy rules and emit signed, hash-chained audit events without mutating payloads, blocking actions, or firing extra model calls.
4. **Placeholder-to-real credential injection & optional semantic guardrails:**
   - Keep Adapter credentials strictly outside guest Wasm and hosted workspaces (`static-inject` / RFC 8693 scoped token exchange at the Adapter/egress boundary).
   - Allow optional out-of-band semantic guardrails (Cortex `ibac` intent-vs-tool check or `sparc` groundedness reflection) strictly for high-risk `adapter.act` calls that pass static grants.

## What Not to Take / Non-Goals

- Running `praxis-proxy/praxis` or `rossoctl/cortex` as a separate TLS-MITM HTTP proxy sidecar in front of Wasm coglets (`coglet` owns its own Router/Adapter boundary and does not need MITM CA decryption).
- Replacing `coglet`'s Adapter `grants()` model — `praxis-policy` layers information-flow control and dynamic policy *on top of* static adapter grants, never weakening them.
- Pulling heavy optional dependencies (`valkey`, `secrets-vault`, `opa`) into the default edge/macOS build; keep feature flags strictly opt-in per runtime profile.

## Shipped so far

- `crates/coglet-runtime/src/session_taint.rs`: host-owned session taint gate with `observe`/`enforce` and journal audit (`cargo test --locked -p coglet-runtime --test session_taint`).
- `crates/coglet-runtime/src/intercept.rs`: per-interceptor `InterceptMode` (`Pipeline::push_with_mode`). An `observe` refusal is audited as `intercept.observed`/`would_deny` and the call proceeds; `enforce` blocks the same call. Static grants (the adapter allowlist) are not `observable` and are refused in observe mode; a failed audit still denies (`cargo test --locked -p coglet-runtime --test intercept_modes`).
- `crates/coglet-runtime/src/intercept_chain.rs`: `ChainedTrace<S: TraceSink>` hash-chains the audit trail (`record_hash = sha256(prev_hash || canonical serde_json of the record)`, genesis prev = 32 zero bytes) and `verify_chain` detects a modified, dropped or reordered record. The hash lives in the wrapper, so `TraceRecord`'s serialized shape and `Pipeline`/`MemoryTrace` behavior are unchanged; an inner sink error still denies with `DenyKind::Audit`. This is tamper-evident, not authenticated: there are no keys, so anyone able to rewrite the whole trail can recompute it, and tail truncation is only detectable against an externally retained head hash (`cargo test --locked -p coglet-runtime --test intercept_chain`).
- `crates/coglet-runtime/src/intercept_chain.rs` also provides `sign_head` / `sign_chain_head`, `verify_signed_chain` and `verify_signed_prefix` over host-supplied `HeadSigner` / `HeadVerifier` traits. The signed message is the domain-separated preimage `coglet.intercept.chain-head.v1 || chain_len_be64 || head`, so a signature is bound to the chain length: truncation after signing, an altered record or head, a bad signature, and replay of an older signed head against a longer chain are all rejected (the last unless the caller explicitly asks for prefix verification). The runtime holds no key material, picks no algorithm and adds no crypto dependency; real key custody (key storage, rotation, the concrete signature algorithm) remains with the host/broker (`cargo test --locked -p coglet-runtime --test intercept_chain_signed`).
- Still open: embedding `praxis-policy` (evaluated in [Evidence & Outcome](#evidence--outcome); nothing merged), in-transit redaction/response filtering, host/broker key custody and a concrete signature algorithm for the audit chain head (the host-trait signing seam is done), production dispatch attachment.

## Acceptance Criteria

- [ ] **Crate evaluation & footprint check:** Prototype spike embedding `praxis-policy` behind a Cargo feature flag in the Router reports binary size, cold-init latency, and MSRV compatibility, with fail-closed startup verified on an unknown policy `kind`.
- [ ] **Session Taint exfiltration test:** A coglet holding both a tainted-source read grant and an external-sink write grant is blocked fail-closed when attempting to pass tainted observation data to the external sink, and succeeds when declassified or explicitly approved out-of-band.
- [ ] **`observe` vs. `enforce` audit test:** Under `observe`, a disallowed `adapter.act` emits a signed audit event without blocking or mutating the trace; flipping to `enforce` blocks the same call deterministically and records the rejection in the journal.

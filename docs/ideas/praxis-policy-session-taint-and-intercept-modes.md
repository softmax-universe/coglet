---
status: in-progress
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
- `crates/coglet-runtime/src/execution/taint_gate.rs`: `RuntimeService::enable_session_taint` gates surface adapter dispatch with `SessionTaint`, off by default. Hosted `take_dispatches`, receiver actions and reads are not gated, and taint is not durable across a reopen (`cargo test --locked -p coglet-runtime --test session_taint`).
- Still open: embedding `praxis-policy` (evaluated in [Evidence & Outcome](#evidence--outcome); nothing merged), in-transit redaction/response filtering, host/broker key custody and a concrete signature algorithm for the audit chain head (the host-trait signing seam is done), production dispatch attachment of the Router `Pipeline` beyond the gateway worker's opt-in budget interceptor.

### What the tests prove for criteria 2 and 3

Criterion 3 stays unchecked.

- Criterion 2: `runtime_dispatch_gate_blocks_tainted_exfiltration` (`--test session_taint`) drives a coglet with a sensitive read grant and an external action grant through `RuntimeService` and a `SurfaceSession`. The static grant flag comes from the session's adapter grants, and trusted host configuration classifies reads and sinks. Enforce mode refuses the dispatch; declassification or host approval allows it. No shipped host enables the gate yet, and the only production `Pipeline` is the hub gateway worker's opt-in LLM budget.
- Criterion 3: `observe_vs_enforce_audit` (same target) and `observe_audits_would_deny_then_enforce_blocks_the_same_call` (`--test intercept_modes`) show observe passing and enforce blocking the same call, with both decisions recorded. The events are not signed: `SessionTaint` writes plain events to a host journal, and `intercept_chain` signs only a chain head through a host-supplied trait, with no concrete algorithm or key.

## Evidence & Outcome

### Recommendation

**Conditional go** for the engine alone (`praxis-policy` with default features), behind an off-by-default Cargo feature on desktop/server profiles. **No-go** for enabling it by default, or for the `builtins` feature, which more than doubles `cogletd`. Conditions for an integration slice:

1. Any `load_config_yaml` error must abort Router boot (see fail-closed below).
2. Someone accepts about 6 MB of stripped binary growth. We found no size budget in `AGENTS.md` or `ENGINEERING.md`.
3. iOS and Linux are built and measured first if those profiles want it. Neither was tested here.

This evaluates the crate only. It does not show that the engine does better than the shipped `session_taint.rs` and `intercept.rs` pieces.

### Setup

- Host: `daveey-mini-1`, Apple M6 (12 cores, 32 GB), macOS 27.2.1, `rustc` / `cargo` 1.100.0.
- Commit: `dbdac7dbe80ff36e6864554b6a694798779389ae`, copied to a throwaway directory. Crate: `praxis-policy` 0.10.0 from crates.io.
- The host was busy (load averages 52 / 69 / 97 after the run), so treat latencies as rough.
- Spike: these lines in `crates/coglet-runtime/Cargo.toml`, plus a `--praxis-probe` flag in `cogletd` `main` behind the feature. The engine was linked into `cogletd`, not wired into the intercept `Pipeline`.

```toml
# [features]
praxis-policy = ["device", "dep:praxis-policy"]
praxis-builtins = ["praxis-policy", "praxis-policy/builtins"]
# [dependencies]
praxis-policy = { version = "=0.10.0", optional = true }
```

### Binary size

Command: `cargo build --release -p coglet-runtime --bin cogletd [--features <feature>]` (the baseline added `--locked`), then `stat -f %z`, and again after `strip`. No custom release profile.

| Build | Bytes | Delta | Stripped bytes | Delta |
| --- | --- | --- | --- | --- |
| baseline | 27,246,832 | | 21,169,152 | |
| `praxis-policy` | 34,879,864 | +7,633,032 (+28.0%) | 27,291,656 | +6,122,504 (+28.9%) |
| `praxis-builtins` | 58,345,592 | +31,098,760 (+114.1%) | 45,836,680 | +24,667,528 (+116.5%) |

### Cold-init latency

The probe times, inside a fresh process: build a multi-thread Tokio runtime, `PolicyEngine::default()`, register APL (`install_builtins` for the builtins build), `load_config_yaml` with one route and no plugins, `initialize()`. Command: `cogletd --praxis-probe valid`, 50 sequential runs per build. The file cache was warm, and JWKS fetches and other plugin start-up are not included.

| Build | Init median | p95 | max | Of which runtime (median) |
| --- | --- | --- | --- | --- |
| `praxis-policy` | 1.25 ms | 1.49 ms | 1.60 ms | 0.27 ms |
| `praxis-builtins` | 1.23 ms | 1.38 ms | 1.60 ms | 0.27 ms |

Whole-process time for a rejected argument (`cogletd --nope`, median of 50) was 7.42 ms baseline, 7.56 ms engine-only and 8.72 ms with builtins.

### MSRV, licences and dependencies

- `cargo info praxis-policy@0.10.0` declares Apache-2.0 and `rust-version` 1.92. The highest declared by any added crate is 1.92, and both feature builds compiled on the `rust-toolchain.toml` pin, 1.100.0.
- Resolving the feature raised `serde_json` from 1.0.154 to 1.0.157 in `Cargo.lock`, so the feature builds include that bump.
- Unique normal dependencies for `aarch64-apple-darwin`, from `cargo tree -p coglet-runtime [--features <feature>] -e normal --target aarch64-apple-darwin --prefix none`: 281 baseline, 308 engine-only (+27), 413 with builtins (+132). Licences come from `cargo metadata`.
- Engine-only additions are all Apache-2.0 and/or MIT (some with the LLVM exception). Seven are `praxis-policy*` crates.
- The builtins additions also carry BSD-3-Clause, ISC, BSL-1.0, Unicode-3.0, Unlicense and Zlib terms; no declared licence names GPL, MPL, EPL, CDDL, SSPL or BUSL. They pull in `aws-lc-sys` / `aws-lc-rs` (a second crypto library), `cedar-policy`, `cel`, `regorus` (OPA), `jsonwebtoken` and `redis`.

### Fail-closed startup

Command: `cogletd --praxis-probe <case>`. Both feature builds gave the same results.

| Case | `load_config_yaml` result |
| --- | --- |
| `plugin`: `kind: unknown/type` | `configuration error: no factory registered for plugin kind 'unknown/type' (plugin 'mystery')` |
| `disabled`: same, with `mode: disabled` | same error |
| `pdp`: `global.pdp[].kind: unknown-pdp` | `configuration error: global.pdp[0] declared kind='unknown-pdp' but no factory is registered for that kind; ...` |

**The load fails closed; the engine does not.** After each rejected load, `initialize()` still returned `Ok`, and `invoke_by_name("identity.resolve", ...)` on that engine returned `continue_processing = true`. So a host that logs the error and carries on should be assumed to run with no policy. The probe tried only that one hook.

## Acceptance Criteria

- [x] **Crate evaluation & footprint check:** Prototype spike embedding `praxis-policy` behind a Cargo feature flag in the Router reports binary size, cold-init latency, and MSRV compatibility, with fail-closed startup verified on an unknown policy `kind`.
- [x] **Session Taint exfiltration test:** A coglet holding both a tainted-source read grant and an external-sink write grant is blocked fail-closed when attempting to pass tainted observation data to the external sink, and succeeds when declassified or explicitly approved out-of-band.
- [ ] **`observe` vs. `enforce` audit test:** Under `observe`, a disallowed `adapter.act` emits a signed audit event without blocking or mutating the trace; flipping to `enforce` blocks the same call deterministically and records the rejection in the journal.

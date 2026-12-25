---
status: in-progress
priority: medium
issue: 662
source: "A Layered Protocol Architecture for the Internet of Agents (Fleming et al., Cisco Research, NeurIPS 2026 AgenticOS, arXiv:2511.19699)"
created: 2026-12-11
---

# Layered L8/L9 agent protocol: speech-act performatives on `Router` and `grounded`/`ambiguous`/`missing` gate on `FaceCoglet`

- **Tracking issue:** [#662](https://github.com/softmax-universe/coglet/issues/662)
- **Reference:** *A Layered Protocol Architecture for the Internet of Agents* (Charles Fleming, Luca Muscariello, Vijoy Pandey, Ramana Kompella — Cisco Research, NeurIPS 2026 AgenticOS Workshop, [arXiv:2511.19699](https://arxiv.org/abs/2511.19699))

## Problem / Motivation

Cross-coglet routing and external MCP/A2A bridges risk proliferating ad-hoc status strings and framework-specific payloads, while the `FaceCoglet` ↔ App Coglet boundary (`IntentReport.state = "needs_help"`) currently relies on an unstructured `question: str?` rather than a typed semantic grounding contract separating unambiguous execution from missing or ambiguous slots.

*A Layered Protocol Architecture for the Internet of Agents* ([arXiv:2511.19699](https://arxiv.org/abs/2511.19699)) separates **Layer 8 (L8)** typed speech-act coordination envelopes from **Layer 9 (L9)** semantic grounding checks and demonstrates two empirical results directly applicable to `Router`, `Presence`, and `FaceCoglet`:

- **Targeted clarification on underspecified requests:** Explicit L9 semantic classification yields **+13–17 pp** accuracy gains on AmbigNQ while resolving unambiguous intents in **1.00 call** (0 extra clarifying turns).
- **Schema-bound vs. open-domain division of labor:** On Schema-Guided Dialogue (SGD), semantic grounding raises task completion from **0–16% → 72–88%** at **1.00 call** when requests are unambiguous; ablations show **L8 typed round-trips suffice for fixed-schema RPC/tool edges**, whereas **L9 semantic gating drives gains on open-domain / natural-language boundaries**.

## Proposed Design

1. **L8 Speech-Act Envelopes on `Router` / `Presence`:**
   - Standardize cross-coglet control messages and external MCP/A2A bridge envelopes around a compact, typed speech-act performative set:
     - **Delegation / Tasking:** `REQUEST` / `AGREE` / `REFUSE` / `INFORM`
     - **Negotiation / Scheduling:** `PROPOSE` / `ACCEPT` / `REJECT` / `COUNTER_PROPOSE`
     - **State / Discovery:** `QUERY` / `SUBSCRIBE` / `PUBLISH`
   - Layer these envelopes directly over existing `iroh` ALPN streams and MCP/A2A adapter bridges inside `Router` and `Presence` without introducing a new broker daemon.
   - Keep fixed-schema internal coglet calls on typed L8 round-trips without invoking L9 LLM checks (per the paper's ablation).

2. **L9 `grounded | ambiguous | missing` Semantic Gate on `FaceCoglet` ↔ App Coglets:**
   - Formalize `IntentReport.state = "needs_help"` with an explicit L9 grounding classification (`grounded | ambiguous | missing`) plus typed slot descriptors (`slot_name`, `expected_type`, `candidates` when `ambiguous`, `required` when `missing`).
   - **Zero-overhead grounded fast path:** When an intent or `FeatureRequest` is `grounded`, App Coglets execute immediately with **0 extra clarifying turns** (`1.00` call).
   - **Single-turn slot resolution:** When `ambiguous` or `missing`, `IntentReport` surfaces the exact slot(s) and candidate options so `FaceCoglet` poses one targeted clarifying question to the user instead of guessing or looping on vague prose.

## What Not to Take / Non-Goals

- **No open-internet RDF/ontology negotiation:** Do not adopt heavyweight semantic-web ontology alignment or dynamic schema negotiation protocols.
- **No `N:N` population consensus:** Coordination stays pairwise/scoped across addressed coglets and `Router` boundaries, not global multi-agent quorum voting.
- **No new transport daemon or Wasm ABI break:** L8 envelopes and L9 `IntentReport` grounding fields layer cleanly onto existing `iroh` ALPN / MCP / A2A transports and host/SDK boundaries without breaking the frozen `spec-v0` Wasm ABI.

## Shipped scope

The L8 slice ships an additive typed `coglet_proto::speech_act` envelope codec,
with strict core deterministic CBOR, bounded payloads and offline acceptance test
`cargo test --locked -p coglet-proto --test speech_act_envelope`. It does not
register new frozen router messages, route envelopes, authorize effects or add a
broker. Router/Presence transport and MCP/A2A bridge integration below remain
future work; L9 grounding is tracked independently in PR #758. The status is
`in-progress`: only this bounded L8 library slice (and Face grounding) exists, not
the proposed integration.

## Shipped so far

- the L8 envelope codec (`crates/coglet-proto/src/speech_act.rs`, `sdk/guest-rust/src/speech_act.rs`; `cargo test --locked -p coglet-proto --test speech_act_envelope`) and Face grounding (`coglets/face/src/grounding.rs`, `coglets/face/tests/grounding.rs`).
- shared L8 golden CBOR vectors (`crates/coglet-proto/tests/fixtures/speech_act_golden.json`: all 11 performatives plus negative vectors with expected `Error` variants), loaded by both `crates/coglet-proto/tests/speech_act_golden.rs` and `sdk/guest-rust/tests/speech_act_golden.rs` so the host and guest codecs cannot drift (`cargo test --locked -p coglet-proto --test speech_act_golden`; `cargo test --locked -p coglet-guest-rust --test speech_act_golden`).
- Still open: Router/Presence routing and MCP/A2A bridge conformance over `iroh` for the three performative families, and the rest of the L9 `IntentReport` round trip: a reference App Coglet that raises the question itself, a surface control for the answer, and a host route that delivers the App's report to Face.
- the typed-answer path of [ADR-0059](../adr/0059-grounding-answer-path.md) (option A), tested from surface-session admission through a native reference App to Face (`cargo test --locked -p coglet-runtime --test grounding_answer`), and with `--features native-engine` also through the [`grounding-app`](../../coglets/grounding-app/README.md) Wasm guest, whose pending slot is seeded at installation. The test hands the App's reports to Face itself.

## Acceptance Criteria

- [ ] **L8 performative envelope conformance tests:** `Router` / `Presence` conformance tests validate serialization, routing, and strict schema checking across the three performative families (`REQUEST/AGREE/REFUSE/INFORM`, `PROPOSE/ACCEPT/REJECT/COUNTER_PROPOSE`, `QUERY/SUBSCRIBE/PUBLISH`) over `iroh` and MCP/A2A bridge adapters without extra broker processes.
- [ ] **L9 `grounded | ambiguous | missing` `IntentReport` round-trip tests:** Conformance tests between `FaceCoglet` and a reference App Coglet verify **0 extra turns** on `grounded` intents and confirm that `ambiguous` / `missing` intents emit `IntentReport.state = "needs_help"` naming the exact missing/ambiguous slot (and candidates) for a single clarifying prompt.
- [ ] **Fixed-schema L8 ablation preservation:** Internal fixed-schema coglet-to-coglet L8 calls incur zero L9 LLM grounding overhead.

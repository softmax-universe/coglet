---
status: in-progress
priority: high
issue: 657
source: String/SFMD (arXiv:2608.28027), Handshake Overhead (arXiv:2610.30151), BROODS/TaskScope, Program-VTC, Context-Progressive Execution, Sparse Value (NeurIPS 2026 AgenticOS)
created: 2026-12-11
---

# Causal staged surfaces, lazy MCP faceting, and root TaskScope budgets in coglet-fast-loop & Router

- **Tracking issue:** [#657](https://github.com/softmax-universe/coglet/issues/657)
- **References:**
  - *String: An Agentic OS Where Every App Is a Markdown File* — Jookyung Song, Nojun Kwak, Simyung Chang ([arXiv:2608.28027](https://arxiv.org/abs/2608.28027), NeurIPS 2026 AgenticOS Spotlight)
  - *The Cost of Saying Hello: Measuring Handshake Overhead in AI Agent Communication Protocols* — Pranav Varshney ([arXiv:2610.30151](https://arxiv.org/abs/2610.30151), [`handshake-benchmark`](https://github.com/pvarshh/handshake-benchmark))
  - *Bounds That Do Not Compose: Measuring OS-Level Containment in Eight Agent Frameworks (BROODS)* — Srinjoy Das, Sourangshu Bhattacharya, et al. ([`SRINJOY59/BROODS`](https://github.com/SRINJOY59/BROODS))
  - *Decomposition-Invariant Entitlement: Fair Scheduling for Agentic LLM Programs (Program-VTC)* — Ahnaf Adib, Sabbir Ahmed, Latifur R. Khan, et al. (NeurIPS 2026 AgenticOS)
  - *Context-Progressive Execution for Governed Agentic Systems* — José M. Mejías, Manish Tewary, et al. (NeurIPS 2026 AgenticOS)
  - *Sparse Value of Continued Inference* — Ansh Kumar (NeurIPS 2026 AgenticOS)
- **Related ideas:** [String SFMD declarative app adapter & causal view staging](string-sfmd-causal-staging.md) (#651), [Pre-allocation MCP catalog budgets](mcpfs-catalog-budget-and-skill-ingest.md) (#513), [Priority think scheduling across many minds](think-scheduling-and-prefix-cache.md) (#381).

## Problem / Motivation

As `coglet-fast-loop` and `Router` coordinate deeper coglet graphs and larger MCP tool catalogs, four OS-layer pathologies emerge across context assembly, protocol setup, budget containment, and scheduling:

1. **Flat tool catalogs & legacy handshakes waste tokens and round-trips:** *String* proves early capability disclosure drops accuracy by up to **23 pts**, whereas causal `/open` + `/act` staging over a constant **53-token** surface cuts wrong actions **28% → 2%** and tokens **-33.5%**. *Handshake Overhead* measures flat MCP injection at **78 tok/cap** (**15,618 tokens** at 200 tools) and legacy SSE setup at **3 RTs / 230 ms** (50 ms RTT), vs. **0 wire RTs** on warm `server/discover` + era-pinning (with explicit `-32022` version rejection).
2. **Per-coglet limits explode under delegation:** *BROODS* probed 8 agent frameworks and proved per-agent `max_turns` fails to compose (`spawn` acts as L3 across all 8): a limit of 5 exploded to **155–186** outbound calls at depth 2 and **425–936** at depth 3.
3. **Fan-out topologies Sybil-starve peer graphs:** *Program-VTC* shows critical-path fairness lets parallel spawn trees seize unbounded shares unless descendant usage rolls up to the root program.
4. **Silent scope expansion & redundant second-pass LLM calls:** Without monotonic root envelopes (*Context-Progressive Execution*) or deterministic early-exit gates (*Sparse Value*: Call 2 helped only 10/128 two-hop queries; gating cut tokens **-34.6%** and runtime **-24.0%**), nested coglets drift in authority and burn redundant turns.

## Proposed Design

1. **53-Token `/open` + `/act` Causal Staging & Lazy MCP Faceting (`coglet-fast-loop` + #651):**
   - Extend #651's SFMD bridge into `coglet-fast-loop`: present a constant ~53-token `/open` + `/act` resident surface, lazily faceting MCP tool schemas only when a view opens and preconditions hold.
   - Adopt modern MCP `server/discover` + era-pinning for 0-RT warm reconnects and fail-fast `-32022` version-mismatch checks; gate prefix-preserving cache ordering on `overlap > 0.2`.
2. **Immutable Root Envelopes & Monotonic Attenuation (`Router`):**
   - Attach an **immutable root envelope** at root coglet spawn (`identity`, `delegation_chain`, `scopes`, `budgets`, `lineage`). Nested `spawn`/forwarding may narrow context and budgets monotonically, never expand them.
3. **Root `TaskScope` Boundary & `Program-VTC` Fair Scheduling (`Router`):**
   - Enforce cumulative `TaskScope` call, token, wall-clock deadline, and cancellation budgets inside `Router`'s outbound HTTP/LLM proxy boundary—holding total calls to the root cap regardless of spawn depth.
   - Track weighted virtual service in `Router` per **root program** (`Program-VTC`), charging all descendant `llm.complete` calls back to the root counter to keep sibling allocation within parity across arbitrary fan-out topologies.
4. **Deterministic First-Pass Early-Exit Gating (`coglet-fast-loop`):**
   - When a fast-loop step's first-pass structured record passes deterministic consistency checks, short-circuit redundant second-pass `llm.complete` refinement calls.

## What Not to Take / Non-Goals

- **Learned/LLM per-subtask routers:** *Routing Without Learning* showed deterministic `MQ × TF(role, p90_tokens)` drove 100% of 2,227 assignments (`r = 0.04–0.20` for LLM subtask inspection); keep `Router` dispatch deterministic.
- **Monolithic central planner:** Keep `coglet` decentralized over peered `Router`s with root `TaskScope` + `Program-VTC`.
- **Breaking `spec-v0` guest ABI:** Envelopes, `TaskScope`, and lazy MCP faceting live in `Router` and `coglet-fast-loop` host/SDK layers.

## Shipped so far

- `crates/coglet-types/src/task_scope.rs` (immutable root envelope, monotonic attenuation, call/token/deadline/cancel budgets), Program-VTC and tree-cap tests in `crates/coglet-llm/tests/task_scope.rs`, and the deterministic early-exit gate `crates/coglet-llm/src/early_exit.rs`.
- `crates/coglet-runtime/tests/task_scope.rs` (`task_scope_tree_cap`, `task_scope_monotonic_envelope`), `task_scope_tree_cap_actual_writers` in `crates/coglet-runtime/src/socket.rs`, and `gateway_tree_cap` / `program_vtc_fairness` in `crates/coglet-llm/tests/task_scope.rs` cover the two ticked criteria. They build depth-3 trees of scope handles rather than spawning coglets.
- Still open: a production host that creates a root `TaskScope` (only local slow-route forwarding derives child scopes outside tests); a caller for the early-exit gate in `coglet-fast-loop` and a task pass-rate measurement (its fixture in `crates/coglet-llm/tests/early_exit.rs` has four cases); the constant-size `/open` + `/act` resident surface with lazily faceted MCP schemas on a 200-tool catalog (`sfmd_view.rs` is an offline spike), and `server/discover` era-pinning with `-32022` rejection.

## Acceptance Criteria

- [ ] **Causal surface & lazy MCP benchmark:** Staged `/open` + `/act` + faceted MCP schemas keep resident surface under 100 tokens on a 200-tool catalog with 0-RT warm `server/discover` reconnects and `-32022` mismatch rejection.
- [x] **BROODS delegation containment test:** Spawning a depth-3 coglet tree with root `TaskScope` `max_calls = 5` caps total outbound LLM/adapter calls across the entire tree at **5** (and propagates root cancellation immediately).
- [x] **Monotonic envelope & `Program-VTC` fairness test:** Child coglets attempting to widen scopes/budgets are rejected fail-closed at `Router`, and a 10× fan-out coglet tree does not starve a 1-wide sibling root program under `Program-VTC` accounting.
- [ ] **Early-exit gating check:** Deterministic first-pass consistency checks skip second-pass `llm.complete` calls on unambiguous traces without reducing task pass rate.

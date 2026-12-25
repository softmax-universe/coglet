---
status: in-progress
priority: medium
issue: 653
source: Moca / rossoctl/moca (Gosia Steinder, NeurIPS 2026 AgenticOS Workshop) & arXiv:2612.00477
created: 2026-12-11
---

# Router intercept layer, boundary-durable crash recovery, and zero-NIC hosted egress (Moca)

- **Tracking issue:** [#653](https://github.com/softmax-universe/coglet/issues/653)
- **References:**
  - *The Harness Is the Bug: Rethinking Agent Execution from the Ground Up* — Gosia Steinder (IBM Research, NeurIPS 2026 AgenticOS Workshop, [`rossoctl/moca`](https://github.com/rossoctl/moca))
  - *Measuring Session State Recovery for Crashed LLM Agents* — Sahil Suneja, Evaline Ju, Maia Iyer, Malgorzata Steinder, Fabio Oliveira (IBM Research, [arXiv:2612.00477](https://arxiv.org/abs/2612.00477))
  - *Towards an Agent Operating System — Lessons from Classical and Cloud OS* — Gosia Steinder, Hubertus Franke (IBM Research, [arXiv:2607.25076](https://arxiv.org/abs/2607.25076))
- **Related ideas:** [Measure real per-step cost; snapshot start if it misses the budget](per-step-cost-and-snapshot-start.md) (#373), [In-memory inference lease & universal per-call spend attribution](in-memory-inference-lease-and-call-attribution.md) (#329), [Pre-allocation MCP catalog budgets and digest-verified MCP Skills `manage.patch` ingestion](mcpfs-catalog-budget-and-skill-ingest.md) (#513).

## Problem / Motivation

`coglet` already improves on Moca's core sandbox substrate in three ways: content-addressed `/data` Git trees and CAOS pure-function workers avoid Moca's mutable KVM workspace affinity and silent idle-reclaim bugs (`#338`), Wasm (`coglet-runtime`) avoids per-exec Firecracker teardown latency (`#307`), and Adapter `grants()` already enforce per-coglet capability scoping (which Moca's shared relay token still lacks).

However, Moca and Steinder et al.'s crash-recovery study highlight three concrete operational patterns that are worth formalizing in `coglet`:

1. **Out-of-band intercept controls:** Moca separates an intercept layer (`rossoctl/cortex`) + task-specific security control plane from the agent so operators can enforce security, cost, and quality controls without changing agent code. In `coglet`, cross-cutting guardrails risk leaking into individual guest coglets or prompts unless the Router / Adapter boundary exposes a first-class intercept pipeline.
2. **Verified crash-boundary durability without VM snapshots:** `arXiv:2612.00477` proves empirically that persisting every tool result before advancing the next LLM call boundary yields **100% lossless recovery at every crash depth** (whereas losing dialogue/tool results drops pass rates and adds 22–25% re-work tokens), and that VM memory snapshots only add value when work state lives unrecorded outside tool results. `coglet`'s journal + `/data` Git tree design aims for this exact guarantee, but should prove it with automated crash-injection conformance tests.
3. **Zero-NIC + host-side egress proxy for hosted/non-Wasm execution (and MCP sandbox wedge):** For hosted cold-path execution on CAOS (replays, forks, `FactoryCoglet` builds) or any non-Wasm shell/build adapter, untrusted code should run with **no guest NIC and no in-sandbox credentials**, routing allowed outbound traffic through a host-side allowlist proxy (`moca-egress` pattern). Exposing a thin `mcp` sandbox bridge (`mocactl sbx mcp` pattern) also lets external workstation coding agents target CAOS/coglet-backed sandboxes and pull back reviewable patches without adopting a new local harness.

## Shipped scope

Part 2 is covered by `cargo test --locked -p coglet-runtime --test crash_boundary_injection`:
a stateless reference Engine runs three LLM/action rounds, with real child-process
kills at each committed request, persisted reply, outcome receipt and consumed
outcome. Recovery uses the existing WAL's journal and `/data` tree; the complete
journal, final state hash and independent adapter dispatch log match the control.
This is an offline coordinator/fixture-Engine proof, not native Wasm execution or
physical-effect exactly-once proof in an ambiguous dispatch window.

Part 1 ships the standalone ordered, fail-closed intercept module and reference
budget/allowlist interceptors, qualified by `cargo test --locked -p coglet-runtime --test intercept_pipeline`.
The opt-in `gateway.intercept` hub setting (`budget`, `observe`) attaches the budget
interceptor to the gateway worker's `llm.complete` dispatch (and `llm.chat`, which the
test does not cover), keeping the
decision records in `llm-gateway.db`; absent leaves dispatch unchanged. Qualified on
Linux by `cargo test --locked -p coglet-hub --lib intercept_`. `adapter.act` and
`manage.patch` are still not attached.

Part 3 is **partially** shipped: `crates/coglet-worker-control/src/egress.rs` is the
host-side policy and audit contract, qualified by
`cargo test --locked -p coglet-worker-control --test egress`. It provides a
default-deny operator allowlist (exact `host:port` and `*.domain`), an `EgressGuard`
that durably records every decision before returning or dialing (an unrecordable
allow is a rejection), a `TcpConnector` that dials only the address it resolved and
vetted (refusing loopback/private/link-local unless the operator opts in), and a
spawn check that refuses credential-shaped env names/values and credential mounts
without logging the value. The check is a best-effort name/prefix lint, not a
secret scanner.

`crates/coglet-worker-control/src/egress_proxy.rs` adds the data path in front of that guard,
qualified by `cargo test --locked -p coglet-worker-control --test egress_proxy`: a library
`serve_connection` that accepts one `CONNECT host:port` on a caller-supplied worker channel
(Unix socket or TCP stream), authorises it only through `EgressGuard::connect`, and otherwise
replies `400/403/502/503` with a status line only (no internal detail). Tunnels are bounded by
request-head size and time, idle time, total duration and bytes per direction; request headers
are never forwarded, and credential injection is not done (tunnels are opaque). It opens no
listener and runs no service; the caller owns accept-loop and concurrency.

It does **not** launch workers or prove the absence of a guest NIC: that needs the
CAOS launcher / protected executor in `daveey-hermes-worker-daemon`, which must
route the worker's only channel through `EgressGuard` and call `check_spawn`
before start. Acceptance 3 therefore stays open until that executor hook lands
(tracked by a linked follow-up card); it must also hand each worker's single channel to
`serve_connection`.

## Proposed Design

1. **Composable Router / Adapter intercept layer:**
   - Formalize an ordered, fail-closed intercept pipeline at the Router / Adapter boundary covering `llm.complete`, `adapter.act`, and `manage.patch`.
   - Keep task-specific policy enforcement, spend/rate budgets, data-governance redaction, and prompt-injection checks strictly in this out-of-band layer so guest coglets remain policy-agnostic and auditable without recompilation.
2. **Crash-boundary durability invariant & fault-injection conformance test:**
   - Codify the boundary rule: every `action.outcome` / `llm.reply` and resulting `/data` tree commit must be durably persisted in the journal before the next step or LLM request is dispatched; no coglet or adapter may rely on uncaptured host-process state across steps.
   - Add a deterministic crash-injection test in `conformance/` that kills `cogletd` / router at every `llm.complete` and `action.outcome` boundary, resumes purely from the journal + `/data` tree, and asserts identical final state hash, identical call sequence, and zero duplicate side-effect dispatches.
3. **Zero-NIC hosted cold-path egress & optional MCP sandbox bridge:**
   - On hosted CAOS cold-path workers and any non-Wasm build/shell adapter, default to **no network interface** inside the sandbox plus a host-side allowlist egress proxy that injects/strips credentials outside the execution boundary.
   - Optionally offer a thin MCP sandbox adapter (`sbx` bridge) that maps external workstation agent tool calls onto a content-addressed CAOS/coglet workspace and returns a reviewable patch without requiring host-pinned mutable disks.

## What Not to Take / Non-Goals

- **Mutable per-session KVM workspace disks + host affinity:** Do not adopt Moca's `SH_WORKSPACE_ROOT/<session_id>` affinity model (`60s` grace `503`s, `workspace_reset` states, silent idle reclaim); keep content-addressed Git trees and pure-function CAOS workers.
- **Per-exec Firecracker microVMs on the coglet hot path:** Wasm (`coglet-runtime`) + optional snapshot start (#373) gives stronger determinism and avoids Firecracker teardown overhead.
- **VM memory checkpointing for crash recovery:** Prefer strict boundary persistence in the journal + `/data` tree over heavy VM snapshot plumbing.
- **Unbound shared relay exec tokens:** Preserve `coglet`'s explicit per-coglet Adapter `grants()` and CAOS per-job secret scoping.

## Acceptance Criteria

- [x] **Router intercept test** (shipped module: `crates/coglet-runtime/src/intercept.rs`, `cargo test --locked -p coglet-runtime --test intercept_pipeline`): The standalone Router/Adapter-boundary pipeline denies a disallowed `adapter.act` or over-budget `llm.complete` fail-closed without modifying guest Wasm, and records an auditable rejection in the trace. The gateway worker attaches only the budget interceptor, opt-in; see Shipped scope.
- [x] **Crash-injection conformance test:** Killing and restarting the runtime at arbitrary `llm.complete` and `action.outcome` boundaries on a multi-step reference coglet reproduces the uninterrupted run's exact final `/data` state hash, call sequence, and zero duplicate adapter side effects using only the journal and `/data` tree.
- [ ] **Zero-NIC hosted egress check** (open: host-side allowlist/audit/credential-refusal contract shipped in `coglet-worker-control::egress`; the no-NIC launch and proxy wiring in the CAOS executor remain): A hosted CAOS cold-path build/tool worker runs with no guest NIC and zero raw credentials in env/filesystem, reaching only operator-allowlisted hosts through the host-side egress proxy and failing closed on any other destination.

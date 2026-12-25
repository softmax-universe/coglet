---
status: in-progress
priority: high
issue: 659
source: rossoctl/context-guru (Apache-2.0)
created: 2026-12-11
---

# ContextGuru `pre_expiry` cache-aware compaction and history-driven tool/skill deferral

- **Tracking issue:** [#659](https://github.com/softmax-universe/coglet/issues/659)
- **Reference:** [`rossoctl/context-guru`](https://github.com/rossoctl/context-guru) ([presets](https://github.com/rossoctl/context-guru/blob/main/docs/reference/presets.md), [cache strategies](https://github.com/rossoctl/context-guru/blob/main/docs/how-to/cache-strategies.md))
- **Related ideas:** [First-person narrator diary & run-aligned context compaction](narrator-diary-and-run-aligned-compaction.md) (#328), [Priority think scheduling across many minds, and a stable prompt prefix](think-scheduling-and-prefix-cache.md) (#381), [Pre-allocation MCP catalog budgets and digest-verified MCP Skills `manage.patch` ingestion](mcpfs-catalog-budget-and-skill-ingest.md) (#513).

## Problem / Motivation

LLM-backed coglets pay two compounding token taxes on long-lived sessions:

1. **Cache-busting compaction:** Eagerly summarizing or rewriting earlier turns while a provider prompt cache is still warm invalidates the cached prefix and *increases* total spend instead of reducing it.
2. **Unused tool/skill catalog tax:** Sending full schemas for every granted MCP tool and installed skill on every `llm.complete` call wastes prefix tokens on capabilities the coglet rarely or never invokes.

ContextGuru demonstrates 15–35% end-to-end API cost reduction by ordering optimizations around **pay less before carrying less**: prompt-cache preservation first, deterministic lossless/structural trimming second, and cache-aware compaction + tool deferral only when they beat cache reuse.

## Proposed Design

1. **`pre_expiry` cache-aware compaction (never bust a warm prefix):**
   - Split stable prompt prefixes from volatile tails (aligning with #381).
   - When context approaches a compaction threshold, stage a background summary in `/data` (or the LLM adapter) **without mutating the live message prefix**. Swap the staged summary into the prompt **only** when (a) the provider prompt cache has already expired (cold return), or (b) the context window hits a hard ceiling (e.g., 90%).
   - Support explicit cache-tiering policies (e.g., `1-hour-on-wait`: promote long prompts `>= 150k` tokens to the 1h cache tier after the first cold rebuild rather than burning keep-alive pings).
2. **Deterministic, zero-LLM trimming ladder before model-backed compaction:**
   - Apply a deterministic, replay-safe preprocessing stage (`conservative` tier: lossless reformatting, duplicate tool-output dedup, superseded-run collapsing, search-result folding) before invoking any model-backed summarization.
3. **History-driven tool & skill deferral + unused-tool cost attribution:**
   - Track per-tool and per-skill invocation frequency in the trace/spend ledger (#329).
   - Combine with #513 (MCP catalog budgets): defer rarely-used tools/skills to **names-only stubs** loaded on demand via tool search (`defer: auto`), and emit periodic unused-tool token-cost reports so operators or the Optimizer can prune dead grants.
4. **Offline replay & `observe` dry-run benchmarking:**
   - Support replaying archived `coglet run` traces against candidate compaction/deferral configs in `observe` mode (zero mutation, zero extra model calls) to verify token savings before enabling in production.

## What Not to Take / Non-Goals

- Running `context-guru`'s Go HTTP proxy as a mandatory external process in front of local Wasm coglets (port the cache-aware state machine and deterministic trimmers directly into `coglet`'s LLM adapter / prompt assembler).
- Model-in-the-loop cold sweeps (`xhigh`/`ultrahigh`) inside deterministic guest Wasm steps — any LLM-backed summarization must execute strictly as an explicit, journaled `llm.complete` or out-of-band adapter step so `coglet replay` remains bit-for-bit deterministic.
- Silently mutating tool-call history in ways that break prompt-cache prefix stability or drop required audit evidence.

## Shipped so far

- `sdk/memory/src/context/pre_expiry.rs` (warm prefix preserved, staged summary activated once at cache expiry or the hard ceiling; `sdk/memory/tests/pre_expiry.rs`) and history-driven tool deferral with token-overhead reporting (`sdk/guest-rust/tests/tool_deferral.rs`, `tool_overhead.rs`).
- `sdk/memory/src/context/trim.rs`: the pure, integer-only `conservative` trimming ladder (`trim_conservative` / `trim_conservative_after`). It collapses exact-duplicate and superseded tool outputs to fixed stub lines, never touches the newest `keep_recent`, pinned, or warm-prefix (`PrefixController` cut) entries, and is idempotent. Its canonical rendering is byte-identical across re-runs, so the SHA-256 state hash is replay-equal (`sdk/memory/tests/trim.rs`).
- `sdk/memory/src/context/trim.rs` also has an opt-in search-result folding rule (default off): for tools listed in `TrimConfig::fold_tools`, an older entry whose non-empty `TrimEntry::result_ids` set is a subset of a later same-tool entry's `result_ids` is replaced by the fixed stub `[trimmed folded into #<id>]` (`TrimReason::Folded`). Partial overlaps, empty id sets, other tools, and the newest `keep_recent`, pinned, or warm-prefix entries are never folded; with `fold_tools` empty the outcome is unchanged. It stays idempotent and replay-equal (`sdk/memory/tests/trim.rs`).
- Offline `observe` comparison: `sdk/memory/examples/trim_replay.rs` ([usage](../../sdk/memory/examples/trim_replay.md)) runs one caller-exported tool-output trace against several named `TrimConfig` candidates and reports bytes before and after, trimmed ids by reason and the canonical rendering, without applying a trim (`sdk/memory/tests/trim_replay_cli.rs`). It does not export traces from `coglet run`.
- Opt-in use in one prompt path: with the `trim` feature of `coglet-guest-rust` and `ChatConfig::trim` set (default off), `chat::AgentLoop` trims the tool results of the `llm.chat` requests it stages; its saved history keeps every output ([`trim_chat_replay.rs`](../../crates/coglet-cli/tests/trim_chat_replay.rs)). Search-result folding is not wired.
- Still open: other prompt paths, including `llm.complete`, and lossless reformatting (not built).

## Acceptance Criteria

- [ ] **Warm-cache preservation test:** A staged compaction summary is **not** injected while the prompt cache clock is warm (below the hard window ceiling), preserving 100% cached-prefix hits; once the cache expires (or window hits ceiling), the staged summary swaps in cleanly on the next `llm.complete`.
- [ ] **Deterministic trimming & replay test:** Enabling the deterministic (`conservative`) trim pipeline reduces input tokens on a multi-step trace with repeated/superseded tool outputs while reproducing the exact same state hash under `coglet replay`.
- [ ] **History-driven tool deferral & attribution test:** Tools with zero invocations over a configurable window are emitted as deferred stubs (loaded on demand when requested), and the trace ledger reports per-tool token overhead saved.

### What the tests prove (2026-12-23)

No criterion is ticked, because each asks for more than the library tests show. Status stays `in-progress`.

- **Warm-cache preservation:** [`pre_expiry.rs`](../../sdk/memory/tests/pre_expiry.rs) shows that
  `PrefixController` keeps the warm prefix byte-identical and swaps the staged summary in at expiry
  or the hard ceiling.
  [`prefix_compaction_replay.rs`](../../crates/coglet-cli/tests/prefix_compaction_replay.rs) shows the
  same through the next `llm.complete` and `llm.chat` of a test guest that holds the controller and
  composes the prefix itself: warm requests equal a no-summary control, the summary swaps in once at
  expiry or the ceiling, and `coglet replay` reaches the run's state hash. Open: no SDK prompt path
  wires the controller, and provider cache hits are not measured.
- **Deterministic trimming and replay:** [`trim.rs`](../../sdk/memory/tests/trim.rs) shows smaller
  output and an equal state hash across re-runs.
  [`trim_chat_replay.rs`](../../crates/coglet-cli/tests/trim_chat_replay.rs) shows smaller `llm.chat`
  input (JSON bytes) on a multi-step trace, and `coglet replay` reaching the run's state hash. Open:
  input tokens are not measured.
- **Tool deferral and attribution:** [`tool_deferral.rs`](../../sdk/guest-rust/tests/tool_deferral.rs)
  shows that unused tools become stubs, and [`tool_overhead.rs`](../../sdk/guest-rust/tests/tool_overhead.rs)
  accounts for schema tokens that the caller supplies. Open: loading a stub on demand, and per-tool
  savings reported by the trace ledger.

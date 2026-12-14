# Ideas & Improvement Candidates (`docs/ideas/`)

This directory holds **1-page improvement candidates and experiment records** for `softmax-universe/coglet`. Each candidate is paired with a GitHub Issue labeled `idea` (or routed through the Repoptimizer v2 `scout -> critic -> promoter` funnel) so parallel workers and humans can claim, test, ship, or record negative/passed results without status merge conflicts. See [OPTIMIZE.md](../../OPTIMIZE.md) for the full Repoptimizer v2 contract.

## Worker Improvement Loop Protocol

1. **Pick work from GitHub Issues or Aurora Kanban** (`idea` label or dispatched `builder` card) to avoid two workers claiming the same item.
2. **Read the linked spec** in `docs/ideas/<slug>.md` for full architectural context, reference implementations, non-goals, and acceptance criteria.
3. **Claim** the issue (comment or assign) before starting implementation.
4. **Ship via the merge queue** (`gh pr merge -R softmax-universe/coglet <n> --merge` — **never** pass `--delete-branch`): in the PR that implements the idea, close out empirical `actuals:` via `repopt propose closeout`, promote finalized architecture notes into `docs/design/` (or mark `status: shipped`), update this index, and include `Closes #<issue>` in the PR description. **Never delete dead ends:** if Critic skips a candidate (`status: passed`) or an experiment is inconclusive/wrong (`status: weak-evidence` or `status: rejected`), preserve the file in `docs/ideas/` with an `## Evidence & Outcome` or `## Decision & Outcome` section so future Scouts and workers never repeat dead ends.

## Frontmatter Schema

Every idea doc starts with YAML frontmatter:

```yaml
---
status: idea        # idea | proposed | ready | in-progress | passed | weak-evidence | rejected | shipped
priority: high      # high | medium | low
issue: 327          # GitHub issue number in softmax-universe/coglet
source: softmax-universe/aide-sdk
created: 2026-12-02
---
```

## Current Ideas

| Idea | Status | Priority | Issue | Source Inspiration |
| --- | --- | --- | --- | --- |
| [Split growing test harnesses](split-growing-test-harnesses.md) | `shipped` | medium | Aurora t_4df9795577f34487 | Coglet test-file growth audit |
| [Adopt `aide-sdk/rust` as a Coglet AIDE 1.0.0 relay adapter](aide-rust-relay-adapter.md) | `idea` | high | [#327](https://github.com/softmax-universe/coglet/issues/327) | `softmax-universe/aide-sdk` (`rust/`) |
| [First-person narrator diary & run-aligned context compaction](narrator-diary-and-run-aligned-compaction.md) | `idea` | high | [#328](https://github.com/softmax-universe/coglet/issues/328) | `softmax-universe/aide-harness` (`narrator.js`, `compaction.js`) |
| [In-memory inference lease & universal per-call spend attribution](in-memory-inference-lease-and-call-attribution.md) | `idea` | high | [#329](https://github.com/softmax-universe/coglet/issues/329) | `softmax-universe/aide-harness` (`inference-lease.js`, `trace.js`) |
| [WAL-safe live hub state export & local replica](wal-safe-hub-snapshot-and-local-replica.md) | `idea` | medium | [#330](https://github.com/softmax-universe/coglet/issues/330) | `softmax-universe/aide-harness` (`export.js`, `fetch-workspace.js`) |
| [Speaker / Builder / Wasm-Policy topology with declarative wakes](speaker-builder-policy-wakes-pattern.md) | `idea` | medium | [#331](https://github.com/softmax-universe/coglet/issues/331) | `softmax-universe/aide-harness` (`agents.json`) |
| [Situational Slug dashboard & blind-first Judge for improvement loop](situational-slug-and-blind-first-judge.md) | `shipped` | high | [#333](https://github.com/softmax-universe/coglet/issues/333) | `softmax-universe/autospec` (`SPEC.md`, `prompts/situational_slug.md`) |
| [Three-tier handoff notes & preserved weak-evidence/rejected ledger](handoff-notes-and-evidence-ledger.md) | `shipped` | medium | [#334](https://github.com/softmax-universe/coglet/issues/334) | `eshear/theory-of-exceptions`, `softmax-universe/autospec` |
| [Sub-5s checkout health check & capped architecture spine](fast-checkout-check-and-capped-spine.md) | `shipped` | medium | [#335](https://github.com/softmax-universe/coglet/issues/335) | `eshear/development-of-exceptions`, `eshear/theory-of-exceptions` |
| [Two-timescale attention context (SASH-style) for the router / fast loop](two-timescale-attention-context.md) | `idea` | medium | [#342](https://github.com/softmax-universe/coglet/issues/342) | `LumineResearch/Lumine2` (SASH memory) |
| [DecisionModelCoglet: real-time observation→action model as a coglet](decision-model-coglet.md) | `idea` | medium | [#343](https://github.com/softmax-universe/coglet/issues/343) | `LumineResearch/Lumine2`, TypeSafe Jev, `softmax-universe/softmax` (`packages/jev`) |
| [Browser adapter lessons from Loopy](loopy-browser-agent-lessons.md) | `in-progress` | high | [#346](https://github.com/softmax-universe/coglet/issues/346) | `softmax-universe/loopy` (`extension/loopy_chrome`, `browser_ext.rs`) |
| [Typed decisions (`decide.ask`) backed by System One models (TypeSafe Jev)](typed-decisions-system-one.md) | `idea` | high | [#349](https://github.com/softmax-universe/coglet/issues/349) | TypeSafe Jev, `softmax-universe/softmax` (`packages/jev`) |
| [Measure real per-step cost; snapshot start if it misses the budget](per-step-cost-and-snapshot-start.md) | `idea` | high | [#373](https://github.com/softmax-universe/coglet/issues/373) | ADR 0001 |
| [Arc-style plan programs for the fast loop (impact-gated, replayable)](arc-plan-programs.md) | `idea` | high | [#377](https://github.com/softmax-universe/coglet/issues/377) | [danielsig/ArcDirector](https://github.com/danielsig/ArcDirector) (Arcs, Impact, `src/conformance/`) |
| [Watches and pinned laws as fast-loop wake triggers and reflexes](watches-and-pinned-laws.md) | `idea` | high | [#378](https://github.com/softmax-universe/coglet/issues/378) | [danielsig/ArcDirector](https://github.com/danielsig/ArcDirector) (Watches, Laws) |
| [Priority think scheduling across many minds, and a stable prompt prefix](think-scheduling-and-prefix-cache.md) | `idea` | medium | [#381](https://github.com/softmax-universe/coglet/issues/381) | [danielsig/ArcDirector](https://github.com/danielsig/ArcDirector) (Think queue, Prompt prefix) |
| [Memory recall ranking, power-law forgetting and per-reader perspective](memory-recall-and-forgetting.md) | `idea` | medium | [#382](https://github.com/softmax-universe/coglet/issues/382) | [danielsig/ArcDirector](https://github.com/danielsig/ArcDirector) (Memory) |
| [Agent dev control over a live world, and a queryable AI log](agent-dev-control-and-ai-log.md) | `idea` | low | [#383](https://github.com/softmax-universe/coglet/issues/383) | [danielsig/ArcDirector](https://github.com/danielsig/ArcDirector) (`mcp/`, `control/`) |
| [Pre-allocation MCP catalog budgets and digest-verified MCP Skills `manage.patch` ingestion](mcpfs-catalog-budget-and-skill-ingest.md) | `shipped` | high | [#513](https://github.com/softmax-universe/coglet/issues/513) | [`openai/mcpfs`](https://github.com/openai/mcpfs) (`catalog_budget.rs`, `help.rs`, `mcp.rs`, `tree.rs`) |
| [Execution-grounded skill capsules (SkillCache) for FactoryCoglet trace compilation](execution-grounded-skill-capsules.md) | `idea` | high | [#649](https://github.com/softmax-universe/coglet/issues/649) | SkillCache (Ni et al., NeurIPS 2026 AgenticOS, [arXiv:2611.10022](https://arxiv.org/abs/2611.10022)) |
| [String SFMD declarative app adapter & causal view staging for LLM coglets](string-sfmd-causal-staging.md) | `idea` | medium | [#651](https://github.com/softmax-universe/coglet/issues/651) | [arXiv:2608.28027](https://arxiv.org/abs/2608.28027) ([`string-os/string`](https://github.com/string-os/string), NeurIPS 2026 AgenticOS) |
| [Router intercept layer, boundary-durable crash recovery, and zero-NIC hosted egress (Moca)](moca-intercept-recovery-and-egress.md) | `in-progress` | medium | [#653](https://github.com/softmax-universe/coglet/issues/653) | [`rossoctl/moca`](https://github.com/rossoctl/moca) (Gosia Steinder, NeurIPS 2026 AgenticOS) & [arXiv:2612.00477](https://arxiv.org/abs/2612.00477) |
| [ClawMMU memory quarantine, revocation counters, write barriers, and evolutionary chains](clawmmu-memory-quarantine-and-evolution.md) | `idea` | high | [#655](https://github.com/softmax-universe/coglet/issues/655) | ClawMMU ([arXiv:2610.28093](https://arxiv.org/abs/2610.28093)), Keep the Receipts, [arXiv:2609.10144](https://arxiv.org/abs/2609.10144), Exact Invalidation, STRATA, Attributing Agent Learning |
| [Execution-bound ManagePort, authority lifecycle, AC-Saga, and recoverability gates](execution-bound-manageport-and-authority-lifecycle.md) | `in-progress` | high | [#656](https://github.com/softmax-universe/coglet/issues/656) | WTB ([arXiv:2609.08472](https://arxiv.org/abs/2609.08472)), Authority Lifecycle, Recoverability ([arXiv:2610.27465](https://arxiv.org/abs/2610.27465)), AC-Saga, CHARON, Source Severance, VerifierContractBench |
| [ClawMMU memory quarantine, revocation counters, write barriers, and evolutionary chains](clawmmu-memory-quarantine-and-evolution.md) | `in-progress` | high | [#655](https://github.com/softmax-universe/coglet/issues/655) | ClawMMU ([arXiv:2610.28093](https://arxiv.org/abs/2610.28093)), Keep the Receipts, [arXiv:2609.10144](https://arxiv.org/abs/2609.10144), Exact Invalidation, STRATA, Attributing Agent Learning |
| [Execution-bound ManagePort, authority lifecycle, AC-Saga, and recoverability gates](execution-bound-manageport-and-authority-lifecycle.md) | `idea` | high | [#656](https://github.com/softmax-universe/coglet/issues/656) | WTB ([arXiv:2609.08472](https://arxiv.org/abs/2609.08472)), Authority Lifecycle, Recoverability ([arXiv:2610.27465](https://arxiv.org/abs/2610.27465)), AC-Saga, CHARON, Source Severance, VerifierContractBench |
| [Causal staged surfaces, lazy MCP faceting, and root TaskScope budgets in coglet-fast-loop & Router](causal-staged-surfaces-and-root-taskscope.md) | `idea` | high | [#657](https://github.com/softmax-universe/coglet/issues/657) | String ([arXiv:2608.28027](https://arxiv.org/abs/2608.28027)), Handshake ([arXiv:2610.30151](https://arxiv.org/abs/2610.30151)), BROODS/`TaskScope`, Program-VTC, Context-Progressive Execution, Sparse Value |
| [Embed Praxis Policy Engine (`praxis-policy`) for Session Taint, `observe`/`enforce` rollout, and semantic guardrails](praxis-policy-session-taint-and-intercept-modes.md) | `idea` | high | [#658](https://github.com/softmax-universe/coglet/issues/658) | [`praxis-proxy/policy`](https://github.com/praxis-proxy/policy) (Rust `praxis-policy`) & [`rossoctl/cortex`](https://github.com/rossoctl/cortex) |
| [ContextGuru `pre_expiry` cache-aware compaction and history-driven tool/skill deferral](context-guru-cache-aware-compaction-and-tool-deferral.md) | `idea` | high | [#659](https://github.com/softmax-universe/coglet/issues/659) | [`rossoctl/context-guru`](https://github.com/rossoctl/context-guru) |
| [Layered L8/L9 agent protocol: speech-act performatives on Router and grounded/ambiguous/missing gate on FaceCoglet](layered-l8-l9-agent-protocol.md) | `idea` | medium | [#662](https://github.com/softmax-universe/coglet/issues/662) | *A Layered Protocol Architecture for the Internet of Agents* (Fleming et al., Cisco Research, NeurIPS 2026 AgenticOS, [arXiv:2511.19699](https://arxiv.org/abs/2511.19699)) |
| [Cornet-Fenced Capsule Executor & Versioned Obligations for Coglet's Distributed Runtime](cornet-fenced-capsule-and-versioned-obligations.md) | `passed` | high | — | `eshear/development-of-exceptions` (`23ef4156`) |
| [Git-Tracked Cell Mail for Durable Cross-Repo Handoffs in Coglet](git-tracked-cell-mail-handoffs.md) | `passed` | medium | — | `eshear/development-of-exceptions` (`9865ecb`) |
| [DISCERN Preserve-at-Write / Resolve-at-Read & Transactional Belief Ledgers for Hub Memory](discern-preserve-at-write-and-belief-ledgers.md) | `proposed` | high | — | `neurips-2026-cl-workshops` |
| [PRO-LONG Programmatic Lossless Journal Querying & Compact Explicit Owned-DB State](prolong-programmatic-journal-and-explicit-state.md) | `proposed` | high | — | `neurips-2026-cl-workshops` |
| [Minimal Recursive Invoke Primitive & MemCryst Bidirectional Memory-Skill Coevolution](minimal-invoke-harness-and-memcryst-skill-coevolution.md) | `proposed` | medium | — | `neurips-2026-cl-workshops` |
| [HyperSkill Composable Skill Hypergraphs & Scope-Aware Experience Reuse](hyperskill-composition-and-scope-aware-reuse.md) | `in-progress` | high | — | `neurips-2026-cl-workshops-batch2` |
| [SLAaaT: Switching Task-Specialized LoRA Adapters as an Explicit Capability Tool](slaaat-lora-adapter-switching-as-tool.md) | `proposed` | medium | — | `neurips-2026-cl-workshops-batch2` |

Product-specific skills and ideas moved to [CraftMax](https://github.com/softmax-universe/craftmax/tree/main/skills/cogent); its [ArcDirector catalog](https://github.com/softmax-universe/craftmax/blob/main/docs/ideas/arcdirector-catalog.md) records the product-specific review.
ArcDirector's System One `choose` is folded into
[typed decisions](typed-decisions-system-one.md) (#349).
| [Bound Vetter schema-rejection retries without changing hold authority](bounded-vetter-schema-rejection.md) | `idea` | high | [#781](https://github.com/softmax-universe/coglet/issues/781) | `Aurora t_19359f9b659b4cec; 2026-12-14 bounded coglet run audit` |

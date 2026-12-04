# Ideas & Improvement Candidates (`docs/ideas/`)

This directory holds **1-page improvement candidates and experiment records** for `softmax-universe/coglet`. Each candidate is paired with a GitHub Issue labeled `idea` so parallel workers and humans can claim, test, ship, or record negative results without status merge conflicts. See [OPTIMIZE.md](../../OPTIMIZE.md) for the full repo optimization contract.

## Worker Improvement Loop Protocol

1. **Pick work from GitHub Issues** labeled `idea` (not `docs/ideas/` directly) to avoid two workers claiming the same item.
2. **Read the linked spec** in `docs/ideas/<slug>.md` for full architectural context, reference implementations, non-goals, and acceptance criteria.
3. **Claim** the issue (comment or assign) before starting implementation.
4. **Ship via the merge queue** (`gh pr merge <n>`): in the PR that implements the idea, promote the finalized doc into `docs/design/` (or mark `status: shipped` / delete the retired idea file), update this index, and include `Closes #<issue>` in the PR description. If an experiment is inconclusive or fails, preserve the file with `status: weak-evidence` or `status: rejected` and an `## Evidence & Outcome` section.

## Frontmatter Schema

Every idea doc starts with YAML frontmatter:

```yaml
---
status: idea        # idea | ready | in-progress | weak-evidence | rejected | shipped
priority: high      # high | medium | low
issue: 327          # GitHub issue number in softmax-universe/coglet
source: softmax-universe/aide-sdk
created: 2026-12-02
---
```

## Current Ideas

| Idea | Status | Priority | Issue | Source Inspiration |
| --- | --- | --- | --- | --- |
| [Adopt `aide-sdk/rust` as a Coglet AIDE 1.0.0 relay adapter](aide-rust-relay-adapter.md) | `idea` | high | [#327](https://github.com/softmax-universe/coglet/issues/327) | `softmax-universe/aide-sdk` (`rust/`) |
| [First-person narrator diary & run-aligned context compaction](narrator-diary-and-run-aligned-compaction.md) | `idea` | high | [#328](https://github.com/softmax-universe/coglet/issues/328) | `softmax-universe/aide-harness` (`narrator.js`, `compaction.js`) |
| [In-memory inference lease & universal per-call spend attribution](in-memory-inference-lease-and-call-attribution.md) | `idea` | high | [#329](https://github.com/softmax-universe/coglet/issues/329) | `softmax-universe/aide-harness` (`inference-lease.js`, `trace.js`) |
| [WAL-safe live hub state export & local replica](wal-safe-hub-snapshot-and-local-replica.md) | `idea` | medium | [#330](https://github.com/softmax-universe/coglet/issues/330) | `softmax-universe/aide-harness` (`export.js`, `fetch-workspace.js`) |
| [Speaker / Builder / Wasm-Policy topology with declarative wakes](speaker-builder-policy-wakes-pattern.md) | `idea` | medium | [#331](https://github.com/softmax-universe/coglet/issues/331) | `softmax-universe/aide-harness` (`agents.json`), `coworld-minecraft-api` |
| [Situational Slug dashboard & blind-first Judge for improvement loop](situational-slug-and-blind-first-judge.md) | `idea` | high | [#333](https://github.com/softmax-universe/coglet/issues/333) | `softmax-universe/autospec` (`SPEC.md`, `prompts/situational_slug.md`) |
| [Three-tier handoff notes & preserved weak-evidence/rejected ledger](handoff-notes-and-evidence-ledger.md) | `idea` | medium | [#334](https://github.com/softmax-universe/coglet/issues/334) | `eshear/theory-of-exceptions`, `softmax-universe/autospec` |
| [Sub-5s checkout health check & capped architecture spine](fast-checkout-check-and-capped-spine.md) | `idea` | medium | [#335](https://github.com/softmax-universe/coglet/issues/335) | `eshear/development-of-exceptions`, `eshear/theory-of-exceptions` |
| [Two-timescale attention context (SASH-style) for the router / fast loop](two-timescale-attention-context.md) | `idea` | medium | [#342](https://github.com/softmax-universe/coglet/issues/342) | `LumineResearch/Lumine2` (SASH memory) |
| [DecisionModelCoglet: real-time observation→action model as a coglet](decision-model-coglet.md) | `idea` | medium | [#343](https://github.com/softmax-universe/coglet/issues/343) | `LumineResearch/Lumine2`, TypeSafe Jev, `softmax-universe/softmax` (`packages/jev`) |
| [Browser adapter lessons from Loopy](loopy-browser-agent-lessons.md) | `idea` | high | [#346](https://github.com/softmax-universe/coglet/issues/346) | `softmax-universe/loopy` (`extension/loopy_chrome`, `browser_ext.rs`) |
| [Typed decisions (`decide.ask`) backed by System One models (TypeSafe Jev)](typed-decisions-system-one.md) | `idea` | high | [#349](https://github.com/softmax-universe/coglet/issues/349) | TypeSafe Jev, `softmax-universe/softmax` (`packages/jev`) |
| [Measure real per-step cost; snapshot start if it misses the budget](per-step-cost-and-snapshot-start.md) | `idea` | high | [#373](https://github.com/softmax-universe/coglet/issues/373) | `softmax-universe/craftmax` (`docs/design.md`), ADR 0001 |

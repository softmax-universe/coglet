# Ideas & Unbuilt Design Docs (`docs/ideas/`)

This directory holds **unbuilt design docs and improvement candidates** for `softmax-universe/coglet`. Each file is paired with a GitHub Issue labeled `idea` so autonomous workers and humans can run a per-repo improvement loop without merge conflicts over status tracking. See [OPTIMIZE.md](../../OPTIMIZE.md) for the full repo optimization contract.

## Worker Improvement Loop Protocol

1. **Pick work from GitHub Issues** labeled `idea` (not `docs/ideas/` directly) to avoid two workers claiming the same item.
2. **Read the linked spec** in `docs/ideas/<slug>.md` for full architectural context, reference implementations, non-goals, and acceptance criteria.
3. **Claim** the issue (comment or assign) before starting implementation.
4. **Ship cleanly:** in the PR that implements the idea, either promote the finalized doc into `docs/design/` (or `docs/adr/`) or delete the retired idea file, update this index, and include `Closes #<issue>` in the PR description.

## Frontmatter Schema

Every idea doc starts with YAML frontmatter:

```yaml
---
status: idea        # idea | ready | in-progress | shipped | rejected
priority: high      # high | medium | low
issue: 327          # GitHub issue number in softmax-universe/coglet
source: softmax-universe/aide-sdk
created: 2026-12-02
---
```

## Current Ideas

| Idea | Priority | Issue | Source Inspiration |
| --- | --- | --- | --- |
| [Adopt `aide-sdk/rust` as a Coglet AIDE 1.0.0 relay adapter](aide-rust-relay-adapter.md) | high | [#327](https://github.com/softmax-universe/coglet/issues/327) | `softmax-universe/aide-sdk` (`rust/`) |
| [First-person narrator diary & run-aligned context compaction](narrator-diary-and-run-aligned-compaction.md) | high | [#328](https://github.com/softmax-universe/coglet/issues/328) | `softmax-universe/aide-harness` (`narrator.js`, `compaction.js`) |
| [In-memory inference lease & universal per-call spend attribution](in-memory-inference-lease-and-call-attribution.md) | high | [#329](https://github.com/softmax-universe/coglet/issues/329) | `softmax-universe/aide-harness` (`inference-lease.js`, `trace.js`) |
| [WAL-safe live hub state export & local replica](wal-safe-hub-snapshot-and-local-replica.md) | medium | [#330](https://github.com/softmax-universe/coglet/issues/330) | `softmax-universe/aide-harness` (`export.js`, `fetch-workspace.js`) |
| [Speaker / Builder / Wasm-Policy topology with declarative wakes](speaker-builder-policy-wakes-pattern.md) | medium | [#331](https://github.com/softmax-universe/coglet/issues/331) | `softmax-universe/aide-harness` (`agents.json`), `coworld-minecraft-api` |
| [Situational Slug dashboard & blind-first Judge for improvement loop](situational-slug-and-blind-first-judge.md) | high | [#333](https://github.com/softmax-universe/coglet/issues/333) | `softmax-universe/autospec` (`SPEC.md`, `prompts/situational_slug.md`) |
| [Three-tier handoff notes & preserved weak-evidence/rejected ledger](handoff-notes-and-evidence-ledger.md) | medium | [#334](https://github.com/softmax-universe/coglet/issues/334) | `eshear/theory-of-exceptions`, `softmax-universe/autospec` |
| [Sub-5s checkout health check & capped architecture spine](fast-checkout-check-and-capped-spine.md) | medium | [#335](https://github.com/softmax-universe/coglet/issues/335) | `eshear/development-of-exceptions`, `eshear/theory-of-exceptions` |
| [Browser adapter lessons from Loopy](loopy-browser-agent-lessons.md) | high | [#346](https://github.com/softmax-universe/coglet/issues/346) | `softmax-universe/loopy` (`extension/loopy_chrome`, `browser_ext.rs`) |
| [Two-timescale attention context (SASH-style) for the router / fast loop](two-timescale-attention-context.md) | medium | [#342](https://github.com/softmax-universe/coglet/issues/342) | `LumineResearch/Lumine2` (SASH memory) |
| [DecisionModelCoglet: real-time observation→action model as a coglet](decision-model-coglet.md) | medium | [#343](https://github.com/softmax-universe/coglet/issues/343) | `LumineResearch/Lumine2`, TypeSafe Jev, `softmax-universe/softmax` (`packages/jev`) |
| [Typed decisions (`decide.ask`) backed by System One models (TypeSafe Jev)](typed-decisions-system-one.md) | high | [#349](https://github.com/softmax-universe/coglet/issues/349) | TypeSafe Jev, `softmax-universe/softmax` (`packages/jev`) |

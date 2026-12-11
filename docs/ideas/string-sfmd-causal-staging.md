---
status: idea
priority: medium
issue: 651
source: arXiv:2608.28027 (string-os/string, NeurIPS 2026 AgenticOS)
created: 2026-12-11
---

# String SFMD declarative app adapter & causal view staging for LLM coglets

- **Tracking issue:** [#651](https://github.com/softmax-universe/coglet/issues/651)
- **Reference:** *String: An Agentic OS Where Every App Is a Markdown File* — Jookyung Song, Nojun Kwak, Simyung Chang ([arXiv:2608.28027](https://arxiv.org/abs/2608.28027), NeurIPS 2026 AgenticOS spotlight; [string-os.org](https://www.string-os.org/), [`github.com/string-os/string`](https://github.com/string-os/string))
- **Related docs:** [App integration](../cogent-design/app-integration.md), [Secrets and adapters](../cogent-design/secrets.md), [Browser adapter lessons from Loopy](loopy-browser-agent-lessons.md), [Pre-allocation MCP catalog budgets](mcpfs-catalog-budget-and-skill-ingest.md)

## Problem / Motivation

LLM coglets interacting with web apps, external APIs, or large tool catalogs face two recurring context/accuracy bottlenecks:

1. **Schema & DOM bloat:** Dumping full adapter `Capabilities` schemas into an LLM coglet's prompt on every turn—or forcing browser automation to scrape human-centric web DOMs—wastes tokens and degrades action selection as catalog size grows.
2. **Per-app adapter proliferation:** Integrating a new web service or internal tool today requires either bespoke adapter code or brittle DOM scripting (`face-browser-do`).

*String* (NeurIPS 2026 AgenticOS) addresses this top-of-stack presentation problem by representing an application as a single **SFMD (String-Flavored Markdown)** document declaring views, typed actions, navigation, and credential slots behind two universal verbs (`/open` and `/act`). Crucially, its evaluation shows that **causal staging**—rendering views progressively and hiding downstream actions until preconditions are satisfied—keeps a constant ~53-token resident interface footprint regardless of catalog size, cuts episode tokens by ~33.5%, and drops wrong-action selection from 28% to 2%.

## Proposed Design

Borrow **SFMD as a declarative view/action grammar** and **causal view staging** at the presentation layer while keeping all execution, isolation, replay, and authority strictly inside `cogletd` (and CAOS for hosted/cold-path workers):

1. **Causal View Staging for LLM Coglets (Prompt / `observe` Projection):**
   - Expose adapter capabilities to LLM coglets via a small resident root index (`~50–100` tokens) and staged partial Markdown views returned by `observe(Read)`, revealing typed `act(Act)` affordances only when the current view's preconditions are met.
   - Pair with [pre-allocation catalog budgets](mcpfs-catalog-budget-and-skill-ingest.md) so staged views stay strictly bounded in bytes/tokens and deterministic under `coglet replay`.
2. **Generic SFMD Adapter (`AdapterApi` Bridge):**
   - Map String's `/open` → `AdapterApi::observe(Read)` and `/act` → `AdapterApi::act(Act)` (`action.outcome`), translating SFMD typed actions into SHA-256-pinned `Capabilities` entries.
   - Enforce `cogletd`'s `Grants`, secret-injection boundaries, and fail-closed admission rather than trusting String's runtime; SFMD files ship as pinned, versioned data in `/code` (or via signed `manage.patch`) so replay sees the exact same document.
   - Optionally leverage SFMD's **dual HTML/Markdown rendering** for human-in-the-loop surfaces where both a person and a coglet inspect the same live app state.
3. **Companion CAOS / `caos-prime` Alignment (Cross-Repo Note):**
   - Because SFMD apps are plain Markdown files, they fit naturally inside content-addressed Git trees (e.g., `caos-prime`'s `.agent/` / `skills/` / `caos-tools/`), allowing `/refine` loops to version and evolve tool surfaces without rebuilding container images. In CAOS, `/act` should dispatch to hermetic, cached CAOS workers (`curry(std/runner, ...)`) rather than raw local shell/HTTP.
   - *(Historical note: Coglet dropped Unforged on 2026-12-01 in favor of `coglet-hub` + CAOS directly; for any standalone Unforged/Git-as-OS work, SFMD blobs compose cleanly with Git-tree state, though String does not address Unforged's hot-path/ref-namespace/CAS problems.)*

## What Not to Take / Non-Goals

- **Do not adopt String's runtime or privilege model:** String lacks Wasm/R3 sandboxing, deterministic `coglet replay`, all-or-nothing step commits, signed bundles, and real-time/streaming adapter primitives (speech deadlines, barge-in, screen overlays). Its coarse provenance-based privilege ("remote page cannot invoke local shell") is strictly weaker than `cogletd`'s capability grants and `SoftmaxMCPHost` pins.
- **No dynamic remote SFMD fetching inside `handle()`:** Any SFMD document rendered or executed for a coglet must be pinned/snapshotted at adapter observation or `manage.patch` boundaries so replay remains deterministic.
- **No changes to frozen `spec-v0` Wasm ABI or wire protocols:** SFMD projection lives in adapter/prompt-builder layers on top of existing `observe` / `act` primitives.

## Acceptance Criteria

- [ ] Prototype causal view staging for an LLM coglet over a multi-tool/multi-view adapter catalog and measure resident interface tokens, episode tokens, and wrong-action rate against flat capability-catalog injection on a deterministic replay fixture.
- [ ] Validate a minimal SFMD-to-`AdapterApi` (`observe`/`act`) bridge that enforces `cogletd` `Grants` and `Capabilities` pins, rejects ungranted/shell actions fail-closed, and passes `coglet replay` bit-for-bit on recorded traces.
- [ ] Document whether dual HTML/Markdown rendering is worth adopting for any Softmax companion/operator UI or should remain out of scope.

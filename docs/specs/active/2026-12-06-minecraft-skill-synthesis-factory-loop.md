# Minecraft Cogent Skill Synthesis, Capability-Gap Ticketing & Hot-Reload

- **Status:** active
- **Created:** 2026-12-06
- **Idea doc:** [docs/ideas/minecraft-skill-synthesis-factory-loop.md](../../ideas/minecraft-skill-synthesis-factory-loop.md)
- **Subsystems:** `skills/minecraft`
- **Sibling repo:** [`softmax-universe/craftmax`](https://github.com/softmax-universe/craftmax) (`connector/aide2.mjs`, `connector/ticket-sink.mjs`, `examples/cogent-e2e/`)

## 1. Problem

`skills/minecraft/` already ships 20 pure-JS `(obs, mem) => act` skills, an AIDE 2 `obs`/`act` runner (`runner.mjs`), `capabilities.mjs`, `skill-recall.js`, and a deterministic offline simulator (`skills/minecraft/tests/`).

Today, when a player asks their Cogent to do something not covered by those 20 static skills, `policy.mjs` can only fail or fall back to a rough match. It cannot:

1. Distinguish between a **missing strategy skill** (composable from currently advertised `mc.*` ops) and a **missing body capability** (requires a `mc.*` op or sensor not present in live `capabilities.mjs`).
2. Synthesize, sandbox-validate, and hot-load a new pure-JS `(obs, mem) => act` skill on the fly without restarting the daemon.
3. File a structured, deduplicated Factory Ticket when a body capability is missing (or synthesis fails verification) and notify the player once the new capability or skill arrives.

## 2. Black-Box Contract

### 2.1 Gap Classifier (`skills/minecraft/gap-classifier.mjs`)
- Pure function `classifyRequest({ request, recallResult, advertisedOps, skills })`:
  - Returns `{ kind: "matched", skillId }` when `skill-recall.js` matches a skill whose required ops are all present in `advertisedOps`.
  - Returns `{ kind: "missing_skill", requiredOps, rationale }` when no existing skill matches, or the matched skill does not cover the intent, **and** the requested task is composable from `advertisedOps`.
  - Returns `{ kind: "missing_capability", missingOps, targetRepo: "softmax-universe/craftmax", rationale }` when the request requires body ops/sensors absent from `advertisedOps` (for example, trading with villagers, riding mounts, or an explicit unsupported action).

### 2.2 Sandboxed Skill Synthesizer & Hot-Loader (`skills/minecraft/synthesizer.mjs` + `library.mjs`)
- `synthesizeSkill({ request, advertisedOps, provider, simulator, synthesizedDir })`:
  - Accepts a pluggable generator `provider` (real LLM in production; deterministic fixture provider in offline CI tests).
  - Enforces a **static safety contract** on generated JS before ever executing it:
    - Pure ESM/JS exporting `{ id, description, requiredOps, step(obs, mem) }`.
    - Forbids `import`/`require` of Node builtins (`fs`, `node:*`, `child_process`, `net`, `http`, `https`), `eval`, `Function`, `process`, and global network access.
    - Every emitted action op must belong to `advertisedOps`.
  - Runs the candidate skill inside the existing deterministic offline simulator (`skills/minecraft/tests/` harness) with bounded ticks (`<= 200` ticks) and verifies it completes cleanly without invalid ops or crashes.
  - On pass: writes the verified skill file into `synthesizedDir` (default `~/.local/share/coglet/skills/minecraft/`) and triggers `library.mjs` hot-reload (`reloadSynthesizedSkills()`) so `skill-recall.js` and `policy.mjs` can execute it immediately without restarting.
  - Bounded retries (`maxAttempts = 2`); on failure, escalates to `factory-ticket.mjs` with `gap_kind: "synthesis_failed"`.

### 2.3 Factory Ticket Filer & Capability-Refresh Wakeup (`skills/minecraft/factory-ticket.mjs` + `policy.mjs`)
- `fileFactoryTicket({ gap, request, worldSummary, advertisedOps, sink })`:
  - Computes a deterministic `dedupe_key` (`craftmax:gap:<normalized_op_or_slug>`) to prevent duplicate tickets on repeated asks.
  - Submits through a pluggable sink (`webhook` for Aurora Kanban / factory intake, `github` for GitHub Issues, or `file` JSONL for offline tests).
  - Persists pending ticket records in policy state so when `capabilities.mjs` receives a live AIDE 2 capability refresh containing the missing op(s), `policy.mjs` marks the ticket resolved and sends an in-world AIDE 2 `chat` notification to the player.
- Replies immediately to the player over AIDE 2 `chat` with a concise message including the ticket ID/URL (e.g., *"I do not have a body act for villager trading yet — I filed a factory ticket (`<id>`) and will let you know when it lands."*).

### 2.4 Non-Goals

- Embedding Minecraft protocol/Paper code in `coglet` (lives in `softmax-universe/craftmax`).
- Running arbitrary unverified code outside the static contract + offline simulator gate.

## 3. Executable Acceptance / Blind-Check Command

Run from the repository root:

```sh
node --test skills/minecraft/tests/*.test.mjs
```

Acceptance from the [idea doc](../../ideas/minecraft-skill-synthesis-factory-loop.md#acceptance-criteria):

- `node --test skills/minecraft/tests/*.test.mjs` proves all 3 paths (`matched`, `missing_skill` -> synthesize + verify + hot-load + run, and `missing_capability` -> deduplicated ticket + capability-refresh wakeup).
- Static safety gate rejects forbidden imports/evals/unadvertised ops before simulator execution.
- Integrates cleanly with `softmax-universe/craftmax` `examples/cogent-e2e/` runner.

## 4. Subsystem Touch-Set

- `skills` (`skills/minecraft/`): classifier, synthesizer, library, ticket filer, policy, and offline simulator tests described above.
- Minecraft protocol/Paper code remains in sibling repo `softmax-universe/craftmax`; no shared root file changes are required by these slices.

## 5. Decomposition Slices

Depends on Wave 1 & Wave 2 Minecraft Skill Packs (shipped, PR #474+), as recorded in the [idea doc](../../ideas/minecraft-skill-synthesis-factory-loop.md).

1. **Slice CG-1:** `skills/minecraft/gap-classifier.mjs` + `skills/minecraft/synthesizer.mjs` + static sandbox checker + `library.mjs` dynamic hot-reload + offline simulator verification tests.
2. **Slice CG-2 (depends on CG-1):** `skills/minecraft/factory-ticket.mjs` + `policy.mjs` wiring (dedupe, chat reply with ticket ID/URL, pending-ticket resolution on capability refresh) + full 3-path offline simulator tests (`matched`, `missing_skill` -> synthesize -> run, `missing_capability` -> ticket -> capability-refresh wakeup).

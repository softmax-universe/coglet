---
status: ready
priority: high
created: 2026-12-06
source: docs/specs/active/2026-12-06-minecraft-skill-synthesis-factory-loop.md
---

# Minecraft Cogent skill synthesis, capability-gap ticketing & hot-reload

- **Subsystem:** skills/minecraft
- **Active spec:** [2026-12-06-minecraft-skill-synthesis-factory-loop.md](../specs/active/2026-12-06-minecraft-skill-synthesis-factory-loop.md)
- **Depends on:** Wave 1 & Wave 2 Minecraft Skill Packs (shipped, PR #474+)

## Problem / Motivation

Close the live loop between a player talking to their Cogent in Minecraft and the autonomous software factory: recall an existing skill when present, synthesize + simulator-verify + hot-load a new pure-JS skill when composable from advertised `mc.*` ops, or file a deduplicated factory ticket when a body capability is missing and notify the player when it lands.

## Proposed Design

- **Slice CG-1:** `gap-classifier.mjs`, sandboxed `synthesizer.mjs`, and `library.mjs` hot-reload with static safety checks and offline simulator gating.
- **Slice CG-2:** `factory-ticket.mjs` + `policy.mjs` integration (pluggable `webhook` / `github` / `file` sink, dedupe, chat reply, and capability-refresh wakeup).

## Acceptance Criteria

- [ ] `node --test skills/minecraft/tests/*.test.mjs` proves all 3 paths (`matched`, `missing_skill` -> synthesize + verify + hot-load + run, and `missing_capability` -> deduplicated ticket + capability-refresh wakeup).
- [ ] Static safety gate rejects forbidden imports/evals/unadvertised ops before simulator execution.
- [ ] Integrates cleanly with `softmax-universe/craftmax` `examples/cogent-e2e/` runner.

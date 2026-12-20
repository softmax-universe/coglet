---
status: shipped
priority: medium
issue: 334
source: eshear/theory-of-exceptions, softmax-universe/autospec
created: 2026-12-02
---

# Three-Tier Handoff Notes & Preserved Weak-Evidence / Rejected Ledger

- **Tracking issue:** [#334](https://github.com/softmax-universe/coglet/issues/334)
- **Reference repos:** `eshear/theory-of-exceptions` (`research/WORKFLOW.md`, `handoffs/README.md`), `softmax-universe/autospec` (`prompts/handoff.md`)

## Problem / Motivation

Mortal worker sessions lose operational lessons when they exit, and deleting failed or inconclusive experiments causes future workers to repeat the same dead ends. Conversely, marking an underpowered attempt as "falsified" kills valid ideas prematurely.

## Proposed Design

1. **Bounded mortal handoffs with 3-tier note routing:** When a worker hits its soft context warning (~75% budget) or finishes a slice, route durable notes into three explicit scopes:
   - `task` / `scope_notes`: state and next step for the specific issue/branch.
   - `project_note`: durable repo facts (verified build commands, tricky invariants).
   - `role_note`: workflow lessons for future `worker` or `judge` runs.
2. **Evidentiary closure standard for `docs/ideas/`:** Distinguish three non-shipped outcomes and keep their records permanently:
   - `rejected`: mathematical/architectural refutation or hard incompatibility.
   - `weak-evidence`: benchmark/prototype was inconclusive or underpowered (record exact scale/commit; never prematurely falsify).
   - `no-result`: finished investigation found no measurable effect; only retry with a changed method or hypothesis.

## Acceptance Criteria

- [ ] Worker handoff template supports structured `task`, `project`, and `role` note sections.
- [ ] `docs/ideas/` lifecycle preserves `weak-evidence` and `rejected` records with commit SHAs instead of deleting them.
## Evidence & Outcome

The repository adopted bounded project/worker/judge notes and the preserved `passed` / `weak-evidence` / `rejected` lifecycle in [PR #408](https://github.com/softmax-universe/coglet/pull/408). See [OPTIMIZE.md](../../OPTIMIZE.md) and [the project notes](../../.repopt/notes/project.md). The shipped lifecycle uses `passed`, not the originally suggested `no-result` status.

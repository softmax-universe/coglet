---
status: shipped
priority: high
issue: 333
source: softmax-universe/autospec
created: 2026-12-02
---

# Situational Slug Dashboard & Blind-First Judge for Improvement Loop

- **Tracking issue:** [#333](https://github.com/softmax-universe/coglet/issues/333)
- **Reference repos:** `softmax-universe/autospec` (`SPEC.md`, `prompts/situational_slug.md`, `prompts/roles/judge.md`)

## Problem / Motivation

Workers starting a fresh improvement cycle waste tokens rediscovering repo health, active peer PRs, and recurring failure hotspots. Meanwhile, reviewers who read the author's PR narrative before running checks are biased toward rubber-stamping plausible-sounding summaries.

## Proposed Design

1. **Situational Slug generator:** Add a lightweight script (e.g., `scripts/situational_slug.py`) that renders a compact snapshot for worker startup:
   - Open `idea` issues (`[READY]` vs `[BLOCKED]`), active PRs, recent merged commits.
   - Multi-scale trend bins (all-time 5-epoch `[E1..E5]` and recent 20 runs `[R1..R4]`) for pass/reject rates and context cutovers.
   - **High-pressure items:** tasks/PRs with `>= 2` rejections or repeated CI failures flagged at the top.
2. **Blind-first Judge protocol:** For independent PR review, withhold the worker's self-summary and handoff notes until the reviewer runs `run_blind_check` (builds/tests + raw diff inspection) and records an initial verdict.
3. **Optional AutoSpec pilot:** Evaluate running `softmax-universe/autospec` on an isolated branch/worktree for self-contained crate tasks while keeping GitHub PRs + merge queue as the landing boundary.

## Acceptance Criteria

- [ ] `situational_slug` script outputs a `< 2 KB` markdown snapshot in `< 3s` from GitHub/git state.
- [ ] Review workflow enforces blind diff/test inspection before reading author notes.
- [ ] High-pressure tasks with repeated rejections surface automatically in the snapshot.
## Evidence & Outcome

The repository adopted the Repoptimizer v2 blind-first review workflow and loop telemetry in [PR #408](https://github.com/softmax-universe/coglet/pull/408), documented in [OPTIMIZE.md](../../OPTIMIZE.md). The original standalone `situational_slug` script and optional AutoSpec pilot were not delivered; the shipped approach uses Repoptimizer bundles and telemetry instead.

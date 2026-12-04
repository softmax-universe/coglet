# OPTIMIZE.md — Making `coglet` Continuously Optimizable

This file defines the standard contract for autonomous workers, reviewers, and humans running a per-repo improvement loop on `softmax-universe/coglet`. It is harness-agnostic (works with Hermes/Aurora Kanban, AutoSpec, Codex, Claude Code, or Antigravity) and follows [`softmax-universe/repoptimizer`](https://github.com/softmax-universe/repoptimizer).

## 1. Fast Orientation

- **Architecture spine:** Start with [README.md](README.md), [docs/cogent-design/README.md](docs/cogent-design/README.md), and [docs/plan.md](docs/plan.md), plus operational memory in [`.repopt/notes/project.md`](.repopt/notes/project.md).
- **Loop manifest & specs:** Machine-readable subsystem boundaries, concurrency caps, bounded campaigns, and self-assessment probes live in [`.repopt/repo-loop.yaml`](.repopt/repo-loop.yaml). Unbuilt 1-page improvement candidates live in [`docs/ideas/`](docs/ideas/README.md) paired with GitHub Issues labeled `idea` (`gh issue list -R softmax-universe/coglet --label idea`). Multi-slice executable specs live in `docs/specs/{proposed,active,implemented}/` (see [`.repopt/SPEC_GUIDE.md`](.repopt/SPEC_GUIDE.md)).
- **Telemetry & burndown:** Run `repopt doctor` to validate loop hygiene and `repopt viz --serve` (or `--out tracker.html`) to view live burnup/burndown, critical-path DAG, idea funnel, and self-assessment probe trends.
- **Landing path:** Open a PR against `main`, wait for required CI checks (`rust`, `python`, `conformance`, `docs`, `go`, `swift-codegen`, `apple-check`, `softmax-mac-gate`) and an independent blind-first review, and enqueue into the `main` merge queue via `gh pr merge <n>` (no merge-method flag; do not rebase merely to catch up).

## 2. How Agents Record New Ideas

Whenever an agent discovers a worthwhile improvement, architectural gap, or out-of-scope follow-up during a task, **do not yak-shave it into the active PR and do not leave it only in chat prose**. Record it as a paired **1-page spec + GitHub Issue** (`repopt idea new "<title>" --create-issue` or manually):

1. **Create a GitHub Issue** labeled `idea`:
   ```sh
   gh issue create -R softmax-universe/coglet \
     --label idea \
     --title "idea: <concise imperative summary>" \
     --body "Design doc: \`docs/ideas/<slug>.md\`\n\n<2-4 sentence summary + source inspiration>"
   ```
2. **Write `docs/ideas/<slug>.md`** (<= 1 page, self-contained, falsifiable) with required YAML frontmatter:
   ```yaml
   ---
   status: idea        # idea | ready | in-progress | weak-evidence | rejected | shipped
   priority: medium    # high | medium | low
   issue: 123          # GitHub issue number
   source: <repo/pr/incident that inspired this>
   created: YYYY-MM-DD
   ---
   ```
   Include: **Problem / Motivation**, **Proposed Design**, **What Not to Take / Non-Goals**, and concrete **Acceptance Criteria**.
3. **Add a row** to the index table in [`docs/ideas/README.md`](docs/ideas/README.md).
4. **Keep idea docs off unrelated feature branches** when possible — land them via a small docs PR through `gh pr merge <n>` so workers on `main` see them immediately.

## 3. Worker Improvement Loop Protocol

1. **Claim via GitHub Issues or Kanban (not git status edits):** Pick an open `idea` issue (or active Kanban card), comment/assign to claim it, and read its linked `docs/ideas/<slug>.md` or `docs/specs/active/<slug>.md`.
2. **Protect the hard part:** Name in one sentence what makes the problem hard before editing code. Do not simplify away the core mechanism just to make tests pass.
3. **Stay inside one subsystem when possible:** Check [`.repopt/repo-loop.yaml`](.repopt/repo-loop.yaml) `subsystems` and respect Ground Rule 7 (shared root files) so orthogonal cards can merge in parallel without unnecessary cross-tree conflicts.
4. **Blind-first verification:** When a second agent reviews or judges a PR, run the black-box conformance/acceptance checks and inspect boundary/refusal behavior **before** reading the author's summary or test prose.
5. **Close the loop cleanly:**
   - **Shipped:** Promote finalized architecture notes into `docs/design/` (or mark `status: shipped` / delete the retired `docs/ideas/<slug>.md`), update [`docs/ideas/README.md`](docs/ideas/README.md), and include `Closes #<issue>` in the PR body.
   - **Failed / inconclusive:** **Never delete the record.** Set `status: weak-evidence` (underpowered/inconclusive) or `status: rejected` (provably wrong or incompatible) and append an `## Evidence & Outcome` section with the exact metrics and commit SHA so future workers never repeat dead ends.
6. **Write the work, not more meta-rules:** Keep `.repopt/notes/{project,worker,judge}.md` concise (`<= 4,000` tokens each) and update this file only when a loop convention genuinely changes.

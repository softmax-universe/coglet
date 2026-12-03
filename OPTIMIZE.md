# OPTIMIZE.md — Making `coglet` Continuously Optimizable

This file defines the standard contract for autonomous workers, reviewers, and humans running a per-repo improvement loop on `softmax-universe/coglet`. It is harness-agnostic (works with Hermes/Aurora Kanban, AutoSpec, Codex, or Antigravity).

## 1. Fast Orientation

- **Architecture spine:** Start with [README.md](README.md), [docs/cogent-design/README.md](docs/cogent-design/README.md), and [docs/plan.md](docs/plan.md).
- **Ideas & backlog:** Unbuilt design docs live in [docs/ideas/](docs/ideas/README.md); the live claimable queue is GitHub Issues labeled `idea` (`gh issue list -R softmax-universe/coglet --label idea`).
- **Landing path:** Open a PR against `main`, wait for required CI checks (`rust`, `python`, `conformance`, `docs`, `go`, `swift-codegen`, `apple-check`, `softmax-mac-gate`), and enqueue into the `main` merge queue (`gh pr merge --merge`).

## 2. How Agents Record New Ideas

Whenever an agent discovers a worthwhile improvement, architectural gap, or out-of-scope follow-up during a task, **do not yak-shave it into the active PR and do not leave it only in chat prose**. Record it as a paired **1-page spec + GitHub Issue**:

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
3. **Add a row** to the index table in [docs/ideas/README.md](docs/ideas/README.md).
4. **Keep idea docs off unrelated feature branches** when possible — land them via a small docs PR so workers on `main` see them immediately.

## 3. Worker Improvement Loop Protocol

1. **Claim via GitHub Issues (not git edits):** Pick an open `idea` issue, comment/assign to claim it, and read its linked `docs/ideas/<slug>.md`.
2. **Protect the hard part:** Name in one sentence what makes the problem hard before editing code. Do not simplify away the core mechanism just to make tests pass.
3. **Blind-first verification:** When a second agent reviews or judges a PR, run the tests and inspect the diff **before** reading the author's summary so verification is independent.
4. **Close the loop cleanly:**
   - **Shipped:** Promote finalized architecture notes into `docs/design/` (or delete the retired `docs/ideas/<slug>.md`), update `docs/ideas/README.md`, and include `Closes #<issue>` in the PR body.
   - **Failed / inconclusive:** Never delete the record. Set `status: weak-evidence` (underpowered/inconclusive) or `status: rejected` (provably wrong or incompatible) with the exact evidence and commit SHA so future workers do not repeat dead ends.
5. **Write the work, not more meta-rules:** Do not scatter new prompt files or ad-hoc instruction docs across the repo; update this file only when a convention genuinely changes.

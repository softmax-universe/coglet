# OPTIMIZE.md — Making `coglet` Continuously Optimizable

This file defines the Repoptimizer v2 contract for autonomous workers, reviewers, shepherds, and humans running a continuous per-repo improvement loop on `softmax-universe/coglet`. It is harness-agnostic (works with Hermes/Aurora Kanban, AutoSpec, Codex, Claude Code, or Antigravity) and follows [`softmax-universe/repoptimizer`](https://github.com/softmax-universe/repoptimizer).

## 1. Fast Orientation

- **Architecture spine:** Start with [README.md](README.md), [docs/cogent-design/README.md](docs/cogent-design/README.md), and [docs/plan.md](docs/plan.md), plus operational memory in [`.repopt/notes/project.md`](.repopt/notes/project.md) and recurring operational rubrics in [`.repopt/pop-quiz.jsonl`](.repopt/pop-quiz.jsonl).
- **Loop manifest & selective funnel:** Machine-readable subsystem boundaries, role separation (`scout -> critic -> promoter -> builder -> judge` + `shepherd`, `accelerate`, `retro`), scanner cadences, selective auto-approval caps, and self-assessment probes live in [`.repopt/repo-loop.yaml`](.repopt/repo-loop.yaml). Unbuilt 1-page improvement candidates live in [`docs/ideas/`](docs/ideas/README.md) paired with GitHub Issues labeled `idea` (`gh issue list -R softmax-universe/coglet --label idea`). Multi-slice executable specs live in `docs/specs/{proposed,active,implemented}/` (see [`.repopt/SPEC_GUIDE.md`](.repopt/SPEC_GUIDE.md)).
- **Telemetry & burndown:** Run `repopt doctor . --run-probes --quiz` to validate loop hygiene, quiz coverage, and self-assessment probes; run `repopt loops --view coglet --unified` and `repopt viz . --serve` (or `--out tracker.html`) to inspect burndown, transitive `rootBlockers`, critical-path DAG, `Roles & ROI` calibration, and probe trends.
- **Landing path (`merge_queue`):** Open a PR against `main`, wait for all 8 required CI checks (`rust`, `python`, `conformance`, `docs`, `go`, `swift-codegen`, `apple-check`, `softmax-mac-gate`) and an unsteered blind-first 3-axis Judge review (`repopt review-bundle`), then enqueue into the `main` merge queue via `gh pr merge -R softmax-universe/coglet <pr> --merge` (or `--auto --merge`). Follow [AGENTS.md](AGENTS.md) for local checks and core CI. Deep Rust qualification uses the immutable PR head or event SHA. Only pre-recall PR heads with no recall tree may defer recall tests. Qualify the integrated guest before release as described in the [source policy](docs/ci-rust-source.md). **Never pass `--delete-branch`** when merge queue is enabled, and do not rebase merely to "catch up" with `main`.

## 2. Selective Proposal Funnel (`scout -> critic -> promoter`)

Whenever an agent discovers a worthwhile improvement, architectural gap, or out-of-scope follow-up during a task, **do not yak-shave it into the active PR and do not leave it only in chat prose**. Discovery spend is capped at `<= 20%` (`approvals.max_discovery_overhead_pct`):

1. **Scaffold via `repopt propose new` or `repopt idea new`:**
   - Read-only Scouts ([`.repopt/roles/scout.md`](.repopt/roles/scout.md)) run scheduled lenses ([`repo-cleanup`](.repopt/lenses/repo-cleanup.md), [`session-gotchas`](.repopt/lenses/session-gotchas.md), [`architecture-reflect`](.repopt/lenses/architecture-reflect.md)) and scaffold candidates via `repopt propose new "<title>" --kind idea|spec --origin scout:<lens> --subsystems <subs>`.
   - Workers spotting out-of-scope wins mid-task record a paired 1-page `docs/ideas/<slug>.md` + GitHub Issue labeled `idea` (`repopt idea new "<title>" --create-issue`) and add a row to [`docs/ideas/README.md`](docs/ideas/README.md).
2. **Required YAML frontmatter (`docs/ideas/<slug>.md`):**
   ```yaml
   ---
   status: idea        # idea | proposed | ready | in-progress | passed | weak-evidence | rejected | shipped
   priority: medium    # high | medium | low
   issue: 123          # GitHub issue number
   source: <repo/pr/incident that inspired this>
   created: YYYY-MM-DD
   ---
   ```
   Include: **Problem / Motivation**, **Proposed Design**, **What Not to Take / Non-Goals**, and concrete **Acceptance Criteria**.
3. **Cold Critic calibration & deterministic routing:**
   - Critic ([`.repopt/roles/critic.md`](.repopt/roles/critic.md)) anchors `estimate:` via `repopt base-rates` and stamps `critic_verdict: pass | reject | approve` plus `requires_human_choice`.
   - Promoter runs `repopt propose route <file> --cp-url $HERMES_AURORA_CP_URL --post-ask`: unambiguous wins within `approvals.auto_approve_limits` (`<= $15` p90, `<= 2` slices, `<= 90m` p90, `<= 2` subsystems, zero `protected_paths`) auto-approve; changes touching `protected_paths` (`AGENTS.md`, `OPTIMIZE.md`, `.repopt/repo-loop.yaml`, `.repopt/steering_eval.py`, `scripts/ci/quarantine.py`, `spec/`), exceeding limits, or requiring a human fork escalate to `aurora_asks` with a 4-part Offer Brief.

## 3. Worker, Judge & Shepherd Loop Protocol

1. **Claim via GitHub Issues or Aurora Kanban:** Pick an open `idea` issue or dispatched `builder` card (`one_card_per_pr: true`), read its linked `docs/ideas/<slug>.md` or `docs/specs/active/<slug>.md`, and name in one sentence what makes the problem hard before editing code.
2. **Stay inside one subsystem & respect `lychee --offline`:** Check [`.repopt/repo-loop.yaml`](.repopt/repo-loop.yaml) `subsystems` and Ground Rule 7 so orthogonal cards merge in parallel without cross-tree conflicts. Every relative Markdown link and `#heading` anchor must resolve offline (`docs.yml` runs `python3 scripts/check_structure.py`, `python3 scripts/check-assets.py`, and `lychee --offline --include-fragments './**/*.md'`).
3. **Unsteered Blind-First 3-Axis Judge:** Judges ([`.repopt/notes/judge.md`](.repopt/notes/judge.md)) generate an unsteered Step 0 bundle (`repopt review-bundle . --spec <spec> --base origin/main --head HEAD`), execute black-box conformance and boundary/refusal checks **before** reading author PR prose, and score `AXIS_1_FAITHFUL`, `AXIS_2_IMPACT`, and `AXIS_3_REPO`.
4. **Close out actuals & preserve every dead end:**
   - **Shipped:** Stamp `actuals:` via `repopt propose closeout <file> --status shipped --cp-url $HERMES_AURORA_CP_URL`, update [`docs/ideas/README.md`](docs/ideas/README.md) (or move completed specs to `docs/specs/implemented/`), and include `Closes #<issue>` in the PR body.
   - **Passed / inconclusive / rejected:** **Never delete the record.** Keep `status: passed` (critic skipped low ROI), `status: weak-evidence` (underpowered/inconclusive), or `status: rejected` (provably wrong or incompatible) in `docs/ideas/` with an `## Evidence & Outcome` or `## Decision & Outcome` section citing exact metrics and commit SHA so future Scouts and workers never repeat dead ends.

## 4. DAG, Shepherd & Queue Operational Invariants

1. **One PR per leaf card (no mega-milestone cards):** Never bundle 3–6 sequential PRs, reviews, and live deploys onto a single worker card (which causes 20–40 lease-sliced runs and 30+ comment history bloat). Decompose into **1-PR leaf cards** (settling in 1–3 runs, `max_runs = 6–10`) plus one thin rollup/cutover card (`max_runs = 16–20` only when unavoidable).
2. **Two-tier DAG dependency split:** Implementation/PR cards depend **only** on frozen contract/spec cards or `git_ancestor` on `main` — **never** on live daemon deployments (`coglet-hub.service`, `cogletd.service`, `cogletd-work.service`) or macOS `Softmax.app` DMG release publication. Rollup/cutover cards hold runtime/release deploy edges.
3. **Tiered `max_runs` & atomic shepherd unblock:**
   - Single-PR leaf cards: `max_runs = 6–10`.
   - Multi-PR rollup/cutover cards (only when unavoidable): `max_runs = 16–20`.
   - Watcher/shepherd cards: set `metadata.role: "shepherd"` (`failure_only_cb: true` so routine wake/poll cycles never trip the circuit breaker). Whenever a shepherd posts an engineering ruling on a child card, clear its `owning_session` hold atomically in the same step.
4. **Queue waits & priority (`>= 3h` `merge_queue` backstop):** Always park queued PRs on native `merge_queue` waits with a `>= 3h` backstop (never 30–60m `timer` polls that wake workers while still queued). Promote red-baseline or release-unblocker PRs with downstream `fan-out >= 3` (`rootBlockers`) to `main-fix` / urgent queue priority; keep routine autonomous worker PRs on the `normal` lane.
5. **Compounding memory budget:** Keep [`.repopt/notes/project.md`](.repopt/notes/project.md), [`.repopt/notes/worker.md`](.repopt/notes/worker.md), and [`.repopt/notes/judge.md`](.repopt/notes/judge.md) concise (`<= 4,000` tokens each) and append recurring session traps to [`.repopt/pop-quiz.jsonl`](.repopt/pop-quiz.jsonl) without deduplicating repeat misses.
6. **Throughput acceleration & post-wave simplification (`accelerate` & `retro`):**
   - **`accelerate` ([`.repopt/roles/accelerate.md`](.repopt/roles/accelerate.md)):** Audits the 6 `/accelerate-graph` bottleneck layers — CI wall-clock drag (3-dot `BASE...HEAD` path filters in `scripts/ci/ci_paths.py`, fast PR smoke vs. `main` shards), append-only hot-file conflict churn ([`.gitattributes`](.gitattributes) `merge=union` on `.repopt/notes/*.md`, `.repopt/pop-quiz.jsonl`, and `docs/ideas/README.md`), and over-serialized subsystem/DAG edges — without weakening crate/sealer or conformance gates.
   - **CI budget invariant:** Softmax Mac deep qualifies changed main on a two-hour
     schedule, preserving full-interval selection and every native test; detection
     of red main is up to two hours later, plus queue/run time. Finish the active
     run and keep the latest pending run. Repeat dispatches require full exact-SHA
     UI/xcframework/universal evidence to skip. WAMR platforms shares a main-push
     slot and finishes active work; Swift may cancel superseded main work.
     PR-number, merge-group and dispatch domains stay isolated. Preserve all eight
     required contexts, three-dot PR filters, queue settings, alarms and the
     main-health hold (lanes stay uncapped: `max_concurrent_runs: null`). Cancelled
     or skipped work supplies no native evidence. Report observed run/queue timings,
     not an assumed speedup (`python3 scripts/ci/test_workflow_concurrency.py -v`).
   - **`retro` ([`.repopt/roles/retro.md`](.repopt/roles/retro.md), `commit_cadence: 10`):** Runs a watermarked 5-lens pass every `>= 10` commits or post-multi-slice spec to land `-N LOC` net-negative simplifications, `< 2s` root-cause guards (`repopt doctor`, unit tests, or [`.repopt/pop-quiz.jsonl`](.repopt/pop-quiz.jsonl)), and `<= 4,000`-token note pruning (exiting with `0` PRs when clean).

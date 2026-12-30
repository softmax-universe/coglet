# Agent instructions

Read docs/plan.md first, especially the Ground rules section. Specs in spec/ are the source of truth, and spec changes go through docs/adr/. Port ideas, never code, from mindister or legacy/v0.
Use the words in [docs/TERMINOLOGY.md](docs/TERMINOLOGY.md) in new prose.
Follow the normative [engineering contract](ENGINEERING.md).

## Iterate locally

Run the smallest relevant test while editing. Before pushing,
run the [affected suites](#local-verification) and record results in the PR.
Use CI for a quick core check on the finished change. Keep broad coverage and
repeat runs local unless they need a platform or release workflow.

## Cohesive slices, one owner, no ceremony chains

These rules supersede older workflow guidance in plans and card bodies (including
the separate closeout-review step in docs/plan.md Ground rule 6); they do not
weaken security, required tests, independent review, or merge-queue gates.

- **Required invariant — one cohesive, working PR per slice (<= 1,500 LOC).**
  Do not split a feature into sequential "dormant/inert prefix" PRs unless one
  cohesive PR would exceed 1,500 changed lines (additions + deletions) or cross
  an independent deploy boundary. Document that exception in the owner card and
  PR description, and split into the fewest independently testable, working
  slices. A file boundary, cold-start cost, or a desire for another proof round
  is not a deploy boundary; do not manufacture smaller slices to evade this rule.
- **Required invariant — one owner card ships end-to-end.** The owner implements,
  tests locally, obtains independent cold review inline, addresses findings, and
  lands through this repository's merge queue (`bb land <branch> --wait` for
  companion Baby Bear work). Do not create separate multi-round proof/review
  cards or serial implement → prove → review → ship handoff chains. Keep evidence
  and review findings on the owner card or PR, not in extra PRs. Complete the
  owner card after verified landing and its required acceptance checks, without
  a second card-level review after the inline independent review has passed.
- **Required invariant — minimize `released` churn.** Complete implementation,
  relevant local tests, and the PR push/submission in the same working run when
  unblocked. Do not release after diagnosis alone or a single-file edit when the
  next implementation/testing step is available. Use a typed wait for external
  CI/merge/deploy work and checkpoint only when genuinely out of runtime/context;
  neither is a reason to create another proof card. Done still requires landing
  and any deployment/acceptance checks the slice actually needs.
- **Suggested mechanism:** implement and test the integrated slice, run one
  inline independent cold review (fix and recheck concrete findings), then submit
  once through the normal queue. Track the existing queued submission rather
  than repeatedly pushing or restarting review. This is a workflow aid, not a
  mandatory number of review rounds; any simpler mechanism satisfying the
  invariants and required gates is valid.

## CONTRIBUTING

- Follow the [plan's Ground rules](docs/plan.md#ground-rules-implementation-context-every-card-follows-these).
- Shared-file rule (Ground rule 7): only the skeleton card creates the root
  `Cargo.toml`, CI workflows, and `conformance/` layout. Later cards work in their
  own crate or directory; any necessary shared-file edit must be minimal and
  rebased on current main. Coordinate with the shared-file owner before editing.
- **ADRs only for breaking frozen contracts (Ground rule 4).** File an ADR in
  `docs/adr/NNNN-short-title.md` **only** when making a breaking change to a
  frozen wire protocol, Wasm ABI, or security/privacy boundary. Do **not** file
  ADRs for test harnesses, fixture clocks, local thresholds, refactors, or
  implementation details — document those in the PR description or code comments.
  When an ADR is genuinely needed, it may land in the same PR unless cross-repo
  coordination requires freezing the contract first.
- **Normative spec precedence over older card bodies:** When an already-merged
  normative spec or ADR on `main` supersedes an older card's transport, protocol
  version, or security/resource mechanism **by tightening security/isolation or
  aligning with the current supported protocol** (without adding spend,
  weakening test/CI gates, or silently dropping user-facing deliverables),
  follow the merged spec on `main` by default instead of blocking for human
  sign-off, and document the spec alignment explicitly in the PR description and
  card comment. Still stop and ask the owner if the conflict weakens security,
  changes user-facing product scope, increases spend, or requires a new ADR/spec
  change.
- **Keep qualification ledgers out of code branches.** Record test runs,
  verification logs, and qualification evidence in PR comments or Kanban card
  attachments rather than adding trailing ledger commits that invalidate
  exact-head CI and review.
- Merging goes through the merge queue on `main`. Once a PR has green CI and its
  independent review, run `gh pr merge <n>` (it enqueues; the queue sets the merge method). Do not
  update the branch from `main` to "catch up": the queue tests the merged
  result, so the reviewed head stays as it is. Rebase only for a real conflict.
  A PR that leaves the queue failed says why in its timeline; fix that and
  re-enqueue.
- **Immediate post-merge card closeout:** Once a card's final slice PR has passed
  all required checks + `merge_group` and GitHub reports the PR `MERGED` onto
  `main`, complete the Kanban card as `done` immediately on merge readback
  (unless the card's own acceptance criteria require a live host/device
  deployment step) — do **not** re-park in `scheduled (github_run)` waiting
  30–50 minutes on post-merge `push` to `main` CI (`repo-manager`'s
  main-health merge hold already guards `main`), so downstream dependent cards fan out
  immediately.

## Local verification

- Follow [convention-factory CI guidance](https://github.com/softmax-universe/convention-factory/blob/main/ci/fast-ci-architecture.md).
  Keep all eight required PR and queue contexts. Their scope is workspace
  hygiene, wire and filesystem behavior, Apple cross-compilation, generated
  contracts, Python and Go SDKs and Swift code generation.
  Run browser tests locally in headless mode. The Chrome extension and its tests
  are in [chromelet](https://github.com/softmax-universe/chromelet).
- **Required invariant — every pull request and merge queue job's own work
  finishes within 60 seconds, with no exceptions.** `check_ci_budget.py` fails a
  slower job, with a cold cache too, and `test_ci_budget.py` rejects a job without
  that check. Move slow work to main, a label or a dispatch instead of raising the
  limit. The time `actions/checkout` took is GitHub's, not the job's own work: the
  check leaves it out and warns when it is long. `timeout-minutes` still bounds it.
  Selected Mac tests therefore run every two hours on changed main in `softmax-mac-deep.yml` (the fast
  `softmax-mac.yml` context does not repeat those tests),
  so run the affected Swift tests locally or request `softmax-mac-deep.yml`
  with the `mac-ci` PR label (or dispatch on your branch) before merging a Mac
  change. Label qualification is explicit deep work, not a required fast PR or
  queue context. The `release`, `Apple runtime
  release` and `Home production runtime` workflows also run on main when their
  paths change: dispatch them on your branch before merging a change to release
  tooling.
- For console changes run `python3 -m unittest discover -s tools/console/tests`
  and `node --test tools/console/tests/*.test.mjs surfaces/observability-ui/test/*.test.mjs`.
- For CI selection changes start with `python3 scripts/ci/test_ci_paths.py`.
  Check Mac scheduling locally with `python3 scripts/ci/test_workflow_concurrency.py`
  and `python3 scripts/ci/test_softmax_mac_paths.py`. Run the full
  `python3 -m unittest discover -s scripts/ci` on Linux.
- Run `cargo clippy --workspace --all-targets --locked -- -D warnings` and
  `scripts/ci/cargo-test --locked -p <changed-crate>` for Rust changes.
  For runtime changes, include the integration target covering database
  recovery and operational surfaces. Run `scripts/ci/apple-check` on Linux for
  Apple portability changes. For Mac app changes, build the app and run the
  affected Swift tests locally, including native fixtures for RuntimeHost.
- For offline reporting changes run `python3 -B -m unittest discover -s tools/offline -v`
  from the repository root. The docs job keeps black-box replay and steering
  checks. Exercise the full report matrix locally.
- For Python SDK or SDK replay changes, run `cd sdk/surface-python && uv run --locked pytest`
  locally. This includes the CLI and replay suites. The automatic Python job
  covers core SDK contracts, transport, fencing and regressions, plus Simulator
  and AIDE. Run the affected suites in `sim` and `surfaces/aide` with the same
  pytest command before pushing.
- For SDK changes run `go test ./...` from `sdk/surface-go` or
  `swift test --package-path sdk/surface-swift` from the repository root.
  The Go deep workflow runs all module and emitter tests. The Swift workflow
  runs the full Swift SDK tests on matching main pushes and on demand.
- Dispatch individual deep workflows for cross-platform checks.
  `rust-deep.yml` and `docs-browser.yml` do not run on PR labels: before merge,
  dispatch them on your branch and record each run URL and qualified SHA in the
  PR. Dispatch again after a new push. `softmax-mac-deep.yml` also accepts the
  `mac-ci` or `full-ci` label on a ready, non-draft PR. Record its run URL and
  qualified SHA; after every new push, remove and reapply the label, since a
  synchronize event does not start deep work. An unrelated label or a skipped
  draft run provides no native qualification. Adding
  `full-ci` to a ready PR requests the conformance, Go, Hub work host and Softmax
  Mac deep workflows. Label runs cover the head at request time. Dispatch `stability` or `surface-readiness`
  for repeated stress tests. A green core check does not qualify a release or
  a cross-architecture publication.
- Optimize CI cost per landed change alongside time to green. Count PR updates,
  merge groups, main runs, retries and cancelled work. Prefer standard hosted
  runners for recurring jobs. Default to at most 8 Linux vCPUs, 8 matrix entries
  and 15 minutes per job. Use measured cold builds or platform requirements
  to justify exceptions. Keep the fast Linux budget checks.
- **Required invariant — latest-main CI without cross-event cancellation.**
  Softmax Mac deep qualifies changed main every two hours, not every push:
  a red main is detected up to two hours later (plus Actions queue/run time).
  Finish the active scheduled run and keep only the latest pending run. Compare
  the full diff since the last fully qualified scheduled/main-dispatch ancestor;
  a partial run can skip its exact head but never seed a later interval.
  Relevant or uncertain inputs retain all selected native tests. A skipped build
  produces no native evidence. Repeat dispatches reuse only full, same-commit,
  UI/xcframework/universal evidence; failures and uncertainty execute normally.
  WAMR platforms finishes its active main push and keeps the latest pending push.
  Swift may cancel an active run for a newer one. Preserve exact-head/queue checks,
  the main-health hold and alarms. Cancelled runs provide no qualification or
  reusable evidence. Events stay isolated and dispatches SHA-scoped. This does
  not authorize manual cancellation, queue-setting changes or lane-cap changes
  (lanes stay uncapped, `max_concurrent_runs: null`).
  Red main holds non-fix merges, not builders.
- A test that fails a required check and passes on rerun goes in `ci/quarantine.toml`
  with an owner card (docs/ci-quarantine.md). Repeated stress runs belong in the
  non-required `stability` workflow, never in a required job.
- Name tests in acceptance criteria. Open a PR with green CI, obtain independent
  review, then merge. A scaffold is not a protocol or conformance implementation.
- Disposable verification disk: `.cargo/config.toml` sets `profile.dev` /
  `profile.test` `debug = 0` and `incremental = false` while keeping
  `debug-assertions` and `overflow-checks` on. Do not change
  `[profile.release]` or `[profile.bench]`. Named check (must pass in both
  modes; `cargo test --release` uses release, `cargo bench` uses bench):
  `cargo test --locked -p coglet-types --test disposable_verify_profile` and
  `cargo test --locked -p coglet-types --release --test disposable_verify_profile`.
  Ordinary tests do not require ELF tools and allow intentional symbol builds
  (`CARGO_PROFILE_TEST_DEBUG=2` for tests; `CARGO_PROFILE_DEV_DEBUG=2` for builds).
  Before approving disposable Linux worker defaults, provision binutils (`readelf`)
  and run the separate artifact gate without symbol overrides:
  `cargo test --locked -p coglet-types --test disposable_verify_profile -- --ignored --exact compiling_profile_strips_dwarf`.
  This gate is Linux-only and deliberately ignored in ordinary portable runs;
  when explicitly selected, missing tools, invalid ELF output, or DWARF fail it.
  Do not interpret a zero-test run on another platform as artifact verification.
  After a disposable run, `cargo clean` unused private target dirs; never share
  writable target directories across concurrent owners.

## Optimizable Repo Contract (`OPTIMIZE.md` & `.repopt/`)

Coglet runs a continuous per-repo autonomous optimization loop coordinated by its standing Hermes Repo Manager session (`project_inbox_coglet`, Aurora lane `coglet`) following [OPTIMIZE.md](OPTIMIZE.md) and [.repopt/SPEC_GUIDE.md](.repopt/SPEC_GUIDE.md) ([`softmax-universe/repoptimizer`](https://github.com/softmax-universe/repoptimizer)):

- **Loop & subsystem manifest:** [.repopt/repo-loop.yaml](.repopt/repo-loop.yaml) defines subsystem touch-sets, merge-queue backpressure caps, verification commands, bounded campaigns, and self-assessment probes.
- **Ideas & executable specifications:** Record out-of-scope improvements as 1-page specs in `docs/ideas/<slug>.md` paired with an `idea` GitHub Issue (`repopt idea new ...`), never yak-shaving them into an unrelated PR. Store unapproved multi-slice proposals in `docs/specs/proposed/` (held for Desktop approval), approved active specs in `docs/specs/active/`, and completed specs in `docs/specs/implemented/` as black-box contracts so Blind-First Judges can verify implementations before reading diffs.
- **Compounding Git memory:** Read [.repopt/notes/project.md](.repopt/notes/project.md) and `.repopt/notes/{worker,judge}.md` at the start of work, and update them in the same commit/PR whenever repo-wide commands or invariants change (`<= 4,000` tokens per file).

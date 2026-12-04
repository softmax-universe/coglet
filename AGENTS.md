# Agent instructions

Read docs/plan.md first, especially the Ground rules section. Specs in spec/ are the source of truth, and spec changes go through docs/adr/. Port ideas, never code, from mindister or legacy/v0.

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
  `red_main_cap` already guards `main`), so downstream dependent cards fan out
  immediately.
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

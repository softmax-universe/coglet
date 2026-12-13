# Lens: Session Gotchas & Friction (`coglet`)

Run `repopt session-digest . --cp-url $HERMES_AURORA_CP_URL --json` and inspect recent `coglet` worker, judge, and shepherd friction, merge-queue evictions, circuit-breaker trips, and Vetter/human escalations:

- **Recurring Coglet agent traps:**
  - Passing `--delete-branch` to `gh pr merge` on a merge-queue repo (breaks GitHub Merge Queue) or rebasing reviewed PRs unnecessarily onto `main`.
  - Broken relative Markdown links or `#heading` fragments failing `lychee --offline --include-fragments './**/*.md'` in `docs.yml`, or asset drift failing `python3 scripts/check-assets.py`.
  - Crate/sealer layering violations caught late by `python3 scripts/check_structure.py`, trailing qualification-ledger commits invalidating exact-head CI, or shared `CARGO_TARGET_DIR` disk bloat.
  - DAG/shepherd stalls: leaf implementation cards mistakenly wired to live daemon deploys or `Softmax.app` DMG releases instead of `git_ancestor`, undersized `max_runs` (`6–10` leaf vs `16–20` milestone), watchers missing `metadata.role: "shepherd"` (`failure_only_cb: true`), or shepherd rulings posted without atomically clearing the child's `owning_session` hold.
- **Note & Pop-Quiz compounding:** Distill terse rules into [`../notes/project.md`](../notes/project.md), [`../notes/worker.md`](../notes/worker.md), and [`../notes/judge.md`](../notes/judge.md) (`<= 4,000` tokens each) and append every recurring miss as an `{"id", "question", "answer_rubric", "source", "created"}` row in [`../pop-quiz.jsonl`](../pop-quiz.jsonl) **without deduplicating repeat misses** so frequency signal stays intact.
- **Sub-2s structural guardrails:** Propose deterministic `scripts/check_structure.py` or `repopt doctor` probes when a static check can catch a recurring failure mode before CI runs.

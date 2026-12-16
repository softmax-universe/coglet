# Session-gotchas: 24-hour friction audit (2026-12-16)

Window: 2026-12-15T13:38Z through 2026-12-16T13:38Z. Scout card `t_4a28a922995e45cb`.
Source checkout: `8536fca51d57f3527884fdaa487b49239c0bf587`.

## Evidence and denominator

The card headline was 353 friction runs (284 failed, 58 timed out, 11 Vetter).
The `repopt` binary is not installed on the worker, so `repopt session-digest`
could not run and no watermark was advanced. Substitute: CP
`GET /v1/lanes/coglet/role-runs?limit=100` (latest 100 runs), then
`GET /v1/cards/<id>` for each of the 29 distinct cards, keeping runs started
in-window that are not done/running: 289 runs (92 released, 83+19+1 Vetter
rejections, 25 pool-exhausted, 8 managed-routing, 11 soft-cap, 3 timed_out,
2 usage-limit, 1 prompt-budget, remainder blocked). This is a card-history
census for recently active cards, not the digest's counters; do not add the
two.

## Clusters (each occurrence retained in `pop-quiz.jsonl`, grouped per card)

- Vetter-executor `Stateless Vetter failed: HTTPError; owning hold unchanged`:
  83 runs on three cards (t_c3c3ab82eef24791, t_0ac5d2c9bf5d4a8f,
  t_25d0422125f34c30), 10:05Z-12:57Z, 0.3-0.9 s each. No status or body.
- Vetter `InvalidVerdict:wait.typed_explicit_target_or_deadline` x19 (18 on
  t_c3c3ab82eef24791, still recurring at 13:37Z) and `wait.only_for_wait_action`
  x1. Same Vetter-output-shape class as the existing
  [bounded proposal](../../docs/ideas/bounded-vetter-schema-rejection.md).
- Provider/dispatch: 25 distinct cards hit `HTTP 429 All eligible accounts
  exhausted for class:standard` between 09:42Z and 11:17Z; 8 runs on four
  cards failed `Managed subscription routing requires an automatic model
  class` (model_used=null, 0 tokens) from 10:12Z to 13:18Z.
- Soft-cap releases x11 and repeated stale blocks: t_1a46307809c74545 blocked
  25 times under a Vetter "no unchanged-source checks" directive; #1050
  (t_62dde92bc1a54ae5) blocked on a Hub promotion test that main already fixed
  (`6ad0a7ef`, `07d5678c`; PR head `80eabefc` is clean and green).
- One `RolePromptBudgetError` (44065B vs 24000B, Working Session Continuity
  32337B) on retro t_25d0422125f34c30.

## Disposition

Required invariant: preserve raw run status, identities, holds and review/queue
controls; none of these clusters is a Coglet product defect. Suggested
mechanism: per-occurrence quiz rows plus two terse worker rules. No product PR:
the writers are the Vetter executor, provider pool and dispatcher, outside this
repo; a static `check_structure.py` probe cannot see them. Static checks do not
apply, and no fleet-failure reduction is claimed.

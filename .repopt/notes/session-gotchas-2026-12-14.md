# Session-gotchas: bounded 24-hour friction audit

Window: 2026-12-13T18:35:53Z through 2026-12-14T18:35:53Z.
Scout card: `t_b43819bef22f4a67`. Eligibility uses run `started_at`.
Source checkout: `fe1610f22f457e39659bb8a8be1b2b9c9491d6aa`.

## Evidence and denominator

`repopt session-digest . --cp-url $HERMES_AURORA_CP_URL --json` returned
862 failed, 8 timed-out and 6 Vetter signals (headline 876). These are
aggregate signals, not 876 distinct failed product tests. Deja and human
friction sources were unavailable. No watermark was advanced.

Selection: fetch the latest 100 lane role-runs, sort by `started_at`, take
the first eight distinct cards with a failed run, then add the first three
not-already-selected digest high-pressure cards. Read the latest five runs
for each of those 11 cards, with no comments/events. This produces 55 distinct
fetched runs: 31 failed, 11 done, 10 released, 3 running. Two running
runs start after the cutoff; eligible denominator: 53 (31 failed, 11 done,
10 released, one running).
The 31 failures are 27 `Connection error.`, two
`InvalidVerdict:wait.typed_explicit_target_or_deadline`, and two
`ControlPlaneError (status=none)`. Vetter history overlaps these run identities;
do not add it as another failure denominator. All 31 recurring occurrences
are retained as new quiz rows, not collapsed into three rows.

Timeout-directed supplement: inspect up to 40 recent run summaries for each
of `t_4d801bb8a82249a8`, `t_4b6db8487de74eb1` and
`t_8f7a781471514641` (40/40/34 returned). The only interrupted/timed-out
match is raw `interrupted` run `39de4f86-9ea8-4fb0-8970-71194db5f34b`,
started 2026-12-14T04:42:19.309231Z; its error records worker-a4's missed
heartbeat lease at 04:52:28.666508Z. It receives its own quiz row. No raw
`timed_out` run was found in this bounded selection; the aggregate eight
remain unattributed. This is not a complete or random lane census.

The six digest Vetter rows, sorted by `started_at`, include failed run
`c435fd7b-5940-4575-ac8d-1b448ace4aa5` at 18:29:11Z followed by a valid
wait decision `1f83ecd3-3862-4050-a1b3-8cbf1ad089b2` at 18:30:45Z on the
same card. Later success does not erase the earlier rejected wait. Neither
summaries nor the provider `task_error`/`timeout` envelope prove a Coglet
product defect, worker wall-clock expiry, or a particular network cause.

## Disposition

Required invariant: preserve raw run status, exact identity, uncertain external
effects, existing holds and review/queue controls. A connection failure, failed
Vetter application and missed heartbeat are different observations. Reconcile
canonical effects before retry; unknown monetary coverage remains unknown.
Suggested mechanism: use bounded run summaries and per-occurrence quiz rows,
not a new controller or static grep over error prose.

Added 32 quiz rows (27 connection, two typed-wait, two CP-error, one lease).
Worker notes, especially their over-budget Verification section, are unchanged;
compaction remains with the retro owner. No new proposal or product PR:
[the existing bounded Vetter proposal](../../docs/ideas/bounded-vetter-schema-rejection.md)
already owns schema-retry design. Checked ideas, including dead-end outcomes,
and proposed/active/implemented specs before disposition. Static checks cannot
predict provider availability or prove live wait application; adding a Coglet
source guard would target the wrong writer. No guard implementation is claimed.

Verification: `repopt doctor . --quiz` passed after the initial 31 rows (65
checks), with the inherited Verification section warning (1166 > 1000 tokens).
Final JSONL, structure and doctor results are recorded in the card handoff.
This audit does not demonstrate a reduction in fleet failures.

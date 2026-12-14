---
status: idea
priority: high
issue: 781
source: Aurora t_19359f9b659b4cec; bounded coglet run audit
created: 2026-12-14
---

# Bound Vetter schema-rejection retries without changing hold authority

## Problem / Motivation

The session-gotchas scanner reported 140 failed, 18 timed-out and 10 Vetter
runs for its 24-hour window. Those counters are not a root-cause inventory:
Vetter failures can already be included in failed runs. Do not add them to
claim a count of unique failures.

A read-only convenience sample found repeated verdict-validation rejections,
not evidence of failing Coglet product tests. Window: 2026-12-13T05:33:34Z
through 2026-12-14T05:33:34Z; eligibility uses run `started_at`, not card
`last_error`. Selection: union of the digest's 14 high-pressure card IDs and
13 recently updated, previously run cards from the first 50-card list page.
The union contains 27 distinct cards and 247 distinct window runs. The live
list endpoint returned the same page for both offset and its returned cursor;
therefore this is neither a complete lane census nor a random sample.

Read each selected card's run summaries/errors and same-run transition events.
Assign one observed primary category per failed/timed-out run:

| Observed category | Runs | Distinct cards | Disposition |
| --- | ---: | ---: | --- |
| Vetter verdict schema rejection | 41 | 7 | Propose bounded retry behavior below |
| Other Vetter exception (ValueError, TypeError, ControlPlaneError) | 17 | 6 | Watch; exception names do not establish causes |
| Session creation outcome unknown | 8 | 5 | Reconcile; never blindly replay |
| Vetter internal-hold action rejected | 5 | 3 | Investigate action/authority mismatch separately |
| Runtime limit exceeded, underlying cause unknown | 3 | 1 | Watch; no test or subprocess attribution |
| Turn outcome unknown | 3 | 2 | Reconcile canonical effects before retry |
| Session storage unavailable | 1 | 1 | Existing persistence recovery path |
| **Total failed/timed-out** | **78** | | |

Other statuses: 130 released, 25 done, 12 blocked, one running and one
interrupted. Released/blocked are not coded as product failures. The leading
observed class is 41/78 (52.6%) of this selected failure denominator, not
52.6% of the lane and not a measured causal improvement opportunity.

Schema-rejection breakdown: 16 unspecified `InvalidVerdict`, 14
`raise_caps.at_least_one_increase`, six `note_rationale.nonempty_strings` and
five `human_authority_reason.required_category`. Sanitized representative
identities (Aurora card / run):

- Cap increase: `t_f0f9d0ffe1b4470c` /
  `458c1943-a018-40ee-9c1f-5e90917fbf45`; same-run `vetter.failed`
  event 222484 records pass 11, action `none`, hold unchanged.
- Independent cap recurrence: `t_dcd04342d1174a7b` /
  `5b0bf093-e2c6-4268-afd9-a5fddce9997e`.
- Empty rationale: `t_3c89183c4d65407f` /
  `7e270a45-f981-4781-a775-b615d7bcb833`; same-run `vetter.failed`
  at 2026-12-13T18:01:57.626426Z.
- Healthy status control: that same card's run
  `1fb949f9-c19c-4215-ba76-dadf5faac406` is `done`; this is an
  administrative status control, not human-labelled product correctness.

The validator's rejection is observed. The raw model verdicts and exact
executing source versions are not established by these summaries; do not
claim the model omitted a field, the validator is wrong, or a prompt fix
would have prevented all 41 runs. Agent/Vetter labels are not human ground truth.

## Proposed Design

Implement one bounded slice in the Vetter-owning worker/controller repository,
not in Coglet's product runtime. Before implementation, locate the live verdict
validator, exception boundary, existing retry state and hold writer. Check
current main and existing repair ownership so this proposal does not duplicate
an already shipped fix.

Required invariant: an invalid verdict causes no cap increase, hold clear,
authority change or external effect. Preserve the original hold and independent
controls. Repeated rejection of an unchanged decision input must not create an
unbounded sequence of immediate LLM runs. Changed authoritative inputs must
remain eligible for normal evaluation.

Suggested mechanism: reuse existing per-hold retry state. Allow at most one
bounded repair attempt carrying only the schema error code and the current
schema/required values; validate again before applying anything. After a second
rejection, retain the hold, record the rejection and use the existing internal
owner-recovery path rather than generating another immediate evaluation. Scope
retry identity to the original hold plus authoritative input revision, not
just card ID or exception text. Use existing CAS/transactions at the writer;
no new signature, daemon, lock service or custody subsystem is proposed.

## What Not to Take / Non-Goals

- Do not weaken schema validation, fabricate rationale/authority categories,
  silently turn invalid `raise_caps` into approval, or automatically raise caps.
- Do not clear genuine human holds or convert technical schema errors into
  human-only asks. This proposal is not authorization to disposition any hold.
- Do not treat storage/create unknown outcomes as safe failed writes. Reconcile
  canonical session creation and external effects before retrying work.
- Do not fix unrelated Coglet runtime tests, move acceptance boundaries, add
  telemetry infrastructure or infer a disk-full cause from a generic banner.
- This PR files a proposal and recurring quiz observations only. It does not
  implement retry suppression or demonstrate reduced fleet failure rates.

## Acceptance Criteria

A future implementation must name its real test command and exercise the live
controller/validator boundary, not just an isolated parser:

- [ ] An unchanged hold/input with repeated invalid verdicts makes at most two
  model calls (initial plus one repair); subsequent dispatch does not call again.
- [ ] Parameterized invalid fixtures cover no-op cap raises, empty rationale,
  missing authority category and generic schema rejection. All retain the hold,
  caps and external state, with an explicit rejection reason.
- [ ] A valid repaired verdict passes the existing validator and applies once;
  duplicate dispatch cannot repeat its effect.
- [ ] A changed authoritative input revision or a genuinely new hold is eligible
  again; unrelated cards are not suppressed. Restart preserves the bound using
  existing durable retry state, without persisting raw private model transcripts.
- [ ] A valid ordinary verdict remains a passing control. Real human holds,
  storage-unknown results and normal CI/merge waits retain their current semantics.
- [ ] Compare independent before/after observations with the same window,
  eligibility, complete pagination and category denominator; preserve unknowns.
  Unit tests alone are not evidence of a reduced live failure rate.

## Filing Verification

For this proposal-only change, run `repopt doctor . --quiz`,
`python3 scripts/check_structure.py`, and the repository's required docs/link
checks. The paired issue remains open until implementation is independently
reviewed, tested and landed; filing this proposal does not close that issue.

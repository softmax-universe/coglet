---
proposal_id: 2026-12-07-checkout-health-and-architecture-orientation
status: active
origin: "promoter:t_47b8f7f5573c4579:idea335"
subsystems: [spec_docs]
touched_paths: [scripts/check_checkout.py, scripts/test_check_checkout.py, docs/cogent-design/README.md, scripts/check_architecture_spine.py, scripts/test_check_architecture_spine.py]
critic_verdict: conditional_pass
requires_human_choice: false
issue: 335
max_runs: 8
estimate:
  slices: 2
  cost_usd_p50: 0.0
  cost_usd_p90: 0.0
  wall_minutes_p50: 30.2
  wall_minutes_p90: 199.8
  runs_p50: 6
  runs_p90: 35
  judge_revisions_p50: 0.0
  judge_revisions_p90: 0.0
  basis: historical 33 unmatched repo samples; dollar costs unknown
escalated_to_inbox: true
escalated_at: "2026-12-07T04:24:15+00:00"
decision: approve_build
approved_by: "vetter:9711f6ae-3eb9-4384-8589-22494165a320"
approved_at: "2026-12-07T04:30:58+00:00"
decision_reason: "Binding ruling card comment45325: approve_both_parallel; $15/spec ceiling; remove only checkout pair broad spec_docs serialization; independent review/CI required."
---

# Checkout health and bounded architecture orientation

Source: [idea335](../../ideas/fast-checkout-check-and-capped-spine.md).

## 1. Problem & Measurable Target

`check_structure.py` checks Cargo layering and sealing rights, not idea-index completeness. The original pass found a product-specific skill proposal missing from the idea index and an existing active-spec section lint failure. Add a read-only preflight under five seconds (excluding Python installation), with no Cargo, npm, Swift, network, optional YAML or third-party dependency. Preserve the existing canonical design spine rather than create another architecture narrative. The current 421-line spine has conceptual sections but lacks an executable checkout-to-subsystem verification map.

## 2. Black-Box Behavioral Contract & Edge Cases

A1 owns `scripts/check_checkout.py` and `scripts/test_check_checkout.py` only. CLI `python3 scripts/check_checkout.py [--root PATH]` returns 0 on valid input, 1 on validation findings, 2 on CLI misuse. Stable sorted path/field diagnostics, no writes or network. Validate required root files Cargo.toml, Cargo.lock, OPTIMIZE.md, docs/plan.md and docs/cogent-design/README.md. For each idea except README, parse the documented scalar frontmatter subset; require status/priority/issue/source/created with valid enums, positive integer issue and ISO calendar date. Reject duplicate keys and malformed scalar fields rather than guess YAML meaning. Recognize existing status values including passed, weak-evidence, rejected, shipped; do not invent no-result. Require exactly one index row linking each idea and no missing index targets. Tests use isolated fixture repos and cover duplicates, missing fields, malformed dates, missing/duplicate index links, valid negative records and missing manifests. Do not fix existing ideas or index in this leaf; report existing failures honestly. Do not duplicate Cargo layering or active-spec section lint.

A2 owns docs/cogent-design/README.md, scripts/check_architecture_spine.py and scripts/test_check_architecture_spine.py only. Add a compact implementation/verification map to the existing spine for all eight currently declared subsystems, with links to canonical docs/code roots and the existing manifest fast-check commands. No architecture rewrite. Checker `python3 scripts/check_architecture_spine.py [--root PATH]` validates the spine is at most 2000 lines, has one row per current manifest subsystem and existing local map targets; this is not a general Markdown/anchor engine. Read the repository's simple manifest subsystem section conservatively with stdlib, rejecting unsupported input rather than silently ignoring it. Fixtures cover cap overflow, missing/duplicate subsystem row and missing link target. Do not duplicate A1's idea validation. A1 never invokes A2, so after explicit path-parallel approval both can be built against this contract independently.

Non-goals: no workflow integration (.github is protected), OPTIMIZE/AGENTS/manifest changes, new global frontmatter schema, modification of existing linters or automatic repair. Keep #335 open because its CI integration criterion is deferred.

## 3. Executable Acceptance / Blind-Check Command

A1: `python3 -m unittest discover -s scripts -p test_check_checkout.py -v`; time real checkout invocation and report findings plus elapsed time. Current baseline may fail until canonical index repair lands; fixture acceptance must still pass and no false success is allowed.

A2: `python3 -m unittest discover -s scripts -p test_check_architecture_spine.py -v && python3 scripts/check_architecture_spine.py`.

Both: `python3 scripts/check_structure.py && bash scripts/check-assets.sh`; offline docs links; independent review and merged PR.

## 4. Subsystem Touch-Set

Both are spec_docs-adjacent tooling. Exact owned paths are frozen in section2/table. No shared implementation/test file. Binding ruling 45325 approves these exact disjoint touchsets as a path-level refinement: remove only A1 -> A2 subsystem_serialization in the dispatched decomposition. Never edit .repopt/repo-loop.yaml to obtain parallelism.

## 5. Decomposition Slices

| # | Slice | Subsystems | Depends on | Paths | Done when |
| --- | --- | --- | --- | --- | --- |
| 1 | Stdlib checkout-health validator with adversarial isolated fixtures | spec_docs | none | scripts/check_checkout.py, scripts/test_check_checkout.py | Fixture unit tests pass; real checkout findings and less-than-five-second timing reported; reviewed PR merged |
| 2 | Bound canonical architecture spine and add subsystem verification map | spec_docs | none | docs/cogent-design/README.md, scripts/check_architecture_spine.py, scripts/test_check_architecture_spine.py | Spine checker and adversarial unit tests pass; all eight current subsystems linked; reviewed PR merged |

## Approval and calibration

Required invariant: dispatch is authorized by binding Vetter ruling 45325 on card t_47b8f7f5573c4579 (approve_both_parallel). Every implementation is one independently reviewed PR merged through the existing main queue. Aggregate execution ceiling is $15 per spec; stop and escalate before reaching it. No protected-path, runtime-service, credential, TCC or release changes.

Calibration: `repopt base-rates --slices 2` returned 33 repo samples, zero matched samples, p50 30.2 minutes and p90 199.8 minutes. All cost observations were zero and cannot establish real dollar cost; cost is UNKNOWN, not free. Scoped telemetry has 17 spec_docs completions (p90 982.8 seconds) and 10 rust_runtime completions (p90 14038.8 seconds), but those are not matched examples of these tasks. Retain conservative repo estimates rather than invent a discount to pass the 90-minute gate. The binding ruling approves a $15 execution ceiling per spec, not a claim of predicted cost; stop and escalate before reaching it.

Cold Critic: checkout checks and measure-first runtime evidence have the best bounded ROI; the existing handoff/evidence ledger and blind-first Judge already cover most of ideas334/333. Defer broad AIDE relay, new memory/attention semantics, narrator injection, inference credentials and snapshot-start changes because they need wider design/security/integration work. MCPFS and product-specific skill consolidation are already assigned; do not repost. Exact disjoint paths do not by themselves override manifest subsystem serialization. Binding ruling 45325 approves exact path-level parallel admission for the checkout pair only. Remove only that broad spec_docs edge; keep all other real dependencies.

Suggested mechanism: use the frozen interface above, exercise positive and adversarial fixtures, obtain blind-first independent review, satisfy exact-head CI, enqueue merge, and verify merged main ancestry. No issue closes until its full original acceptance criteria are met; these are bounded phases only.

## Decision & Outcome

Approved (`approve_build`) by `vetter:9711f6ae-3eb9-4384-8589-22494165a320`: Binding ruling card comment45325: approve_both_parallel; $15/spec ceiling; remove only checkout pair broad spec_docs serialization; independent review/CI required.

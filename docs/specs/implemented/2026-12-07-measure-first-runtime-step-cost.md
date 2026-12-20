---
proposal_id: 2026-12-07-measure-first-runtime-step-cost
status: shipped
origin: "promoter:t_47b8f7f5573c4579:idea373"
subsystems: [rust_runtime, spec_docs]
touched_paths: [crates/coglet-runtime/examples/step_cost_probe.rs, crates/coglet-runtime/examples/step_cost_support/, tools/offline/]
critic_verdict: conditional_pass
requires_human_choice: false
issue: 373
max_runs: 10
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
approved_at: "2026-12-07T04:31:17+00:00"
decision_reason: "Binding ruling card comment45325: approve_both_parallel; $15/spec ceiling; independent review and CI required."
closed_at: "2026-12-16T23:15:09+00:00"
actuals:
  slices: 2
  runs: 3
  judge_revisions: 0
  active_work_minutes: 33.594167
  lead_time_minutes: 33.6
  cost_ratio_vs_p50: null
evidence_hashes:
  docs/evidence/step-cost/README.md: 1f0add69a6921d10326765631f4aa5a26b3356fa9a72a0dbbc6b15e4c8285a33
watched_files: [docs/evidence/step-cost/README.md]
evidence_commit: 0cff8f5af2c57e4428d6b2885c10dc95592440db
previous_spec_paths: [docs/specs/active/2026-12-07-measure-first-runtime-step-cost.md]
---

# Measure-first real runtime step cost

Source: [idea373](../../ideas/per-step-cost-and-snapshot-start.md). Phase1 only; do not close #373 or claim its full matrix qualified.

## 1. Problem & Measurable Target

ADR0001 engine-only instantiation figures do not establish end-to-end runtime step latency. Produce an opt-in bounded native WAMR probe using existing public runtime APIs and a deterministic stateful guest. Preserve raw observations rather than optimize first. One coglet, 10Hz, 20 warmup and 100 measured steps; no 100/1000 coglet sweep, Face/JS workload claim or Wasmtime parity in this phase. Cap runtime to 120 seconds after build.

## 2. Black-Box Behavioral Contract & Edge Cases

B1 owns crates/coglet-runtime/examples/step_cost_probe.rs and examples/step_cost_support/ only. Use existing dependencies and APIs: no Cargo manifest/lock changes, no production runtime edits and no new instrumentation hooks. Must exercise real WAMR plus runtime admission, guest /data read/write, state hash and durable journal commit, with a deterministic effect dispatched to a fixture-local recording adapter. No network, user data, private corpus or live service handles. Measure external end-to-end wall times; if internal phases cannot be observed through existing APIs, mark them unavailable instead of pretending to provide a breakdown. Check each effect and final state/journal replay. If existing APIs cannot support this within scope, escalate the exact file:line seam instead of benchmarking Engine alone. Source-unit tests cover config refusal and deterministic sample validation. Smoke invocation `cargo run --locked -p coglet-runtime --features native-engine --example step_cost_probe -- --out "$OUT" --warmup 20 --steps 100 --rate-hz 10`; emit errors nonzero, never fill missing samples with synthetic timings. Use fresh isolated scratch storage and remove only fixture-owned data.

Frozen JSONL v1 contract (this spec owns it; neither builder changes it unilaterally): one JSON object per completed step; required fields schema_version=1, run_id(string), source_commit(40 lowercase hex), host(string), engine="wamr", workload="stateful-runtime-v1", coglets=1, rate_hz=10, sample_index(nonnegative integer), warmup(bool), step_ns(nonnegative integer), event_to_effect_ns(nonnegative integer), missed_slot(bool), state_hash(string SHA256), outcome="ok", phases_ns(object of named nonnegative integer durations, empty allowed). `step_ns` is monotonic elapsed from immediately before runtime step admission through durable commit and local effect recording; event_to_effect_ns includes scheduling delay from planned input arrival. Do not imply equal start boundaries. Timings are host observations, never replay inputs. Record git/host/config once per sample for standalone provenance. Error steps are reported on stderr and abort the run, not successful samples. No credentials, absolute user paths or event payloads. Partial runs remain partial.

B2 owns the step report in tools/offline/ (step.py, tests/test_step.py and step.md). Stdlib offline CLI `python3 -B -m tools.offline cost step INPUT.jsonl --json` strictly validates v1 types/ranges/provenance and rejects mixed run_id/source_commit/host/config, duplicate or gapped sample_index, malformed JSON, invalid hashes, unsupported version, unknown engine/workload, zero measured samples or fewer than configured measured samples when `--expected-steps N` is passed. JSON output contains provenance, warmup_count, measured_count, nearest-rank p50/p99, max of step_ns and event_to_effect_ns, missed_slots count. Explain nearest-rank: sort n samples and select ceil(p*n)-1 for p in {0.5,0.99}. Never merge warmup or failed runs into quantiles. Raw input remains unchanged. Tests include known hand-checked sequences, truncated input, negative/bool-as-number, NaN and duplicate/gap cases. No extrapolation to voice/JS/concurrency. README commands explain how to run B1 once landed. B2 may land using contract fixtures; final real producer/report integration remains a post-merge check, not a prerequisite to start its implementation.

Non-goals: snapshot start, instance reuse, ABI/package changes, production scheduling changes, new dependencies, credential/provider calls, release/deployment or fabricated performance budgets. Implementation-slice benchmark evidence goes in PR/card attachments, not trailing commits that invalidate CI. The subsequent evidence-only integration PR may commit unchanged raw JSONL, its validated report and provenance under `docs/evidence/step-cost/`, with the idea evidence/status update; review and CI must cover that exact committed head.

## 3. Executable Acceptance / Blind-Check Command

B1: `cargo test --locked -p coglet-runtime --features native-engine --example step_cost_probe` and the smoke invocation above with raw output attached; actual WAMR/runtime custody and replay must be demonstrated, not MockEngine.

B2: `python3 -B -m unittest tools.offline.tests.test_step -v`; negative CLI cases exit nonzero. After B1 merges, run `python3 -B -m tools.offline cost step` against its actual raw output with --expected-steps 100; attach the result and preserve the original samples.

Both: `python3 scripts/check_structure.py`; independent exact-head review, required CI and merged PR.

## 4. Subsystem Touch-Set

B1 rust_runtime, exact example/support paths only. B2 spec_docs operational tooling, exact tools/offline/ subtree only. No root module, production provider, MCPFS coglet-proto or product files. All source contract decisions are frozen here. No service/deploy dependencies. Distinguish independent implementation admission from the later cross-slice integration evidence.

## 5. Decomposition Slices

| # | Slice | Subsystems | Depends on | Paths | Done when |
| --- | --- | --- | --- | --- | --- |
| 1 | Native WAMR real-runtime step cost probe with raw custody evidence | rust_runtime | none | crates/coglet-runtime/examples/step_cost_probe.rs, crates/coglet-runtime/examples/step_cost_support/ | Actual bounded WAMR run and replay pass; raw schema-v1 samples attached; reviewed PR merged |
| 2 | Strict offline step-cost sample validator and percentile report | spec_docs | none | tools/offline/ | Adversarial fixture tests and CLI pass; reporting preserves provenance and rejects invalid runs; reviewed PR merged; real-probe integration recorded after producer lands |

## Approval and calibration

Required invariant: dispatch is authorized by binding Vetter ruling 45325 on card t_47b8f7f5573c4579 (approve_both_parallel). Every implementation is one independently reviewed PR merged through the existing main queue. Aggregate execution ceiling is $15 per spec; stop and escalate before reaching it. No protected-path, runtime-service, credential, TCC or release changes.

Calibration: `repopt base-rates --slices 2` returned 33 repo samples, zero matched samples, p50 30.2 minutes and p90 199.8 minutes. All cost observations were zero and cannot establish real dollar cost; cost is UNKNOWN, not free. Scoped telemetry has 17 spec_docs completions (p90 982.8 seconds) and 10 rust_runtime completions (p90 14038.8 seconds), but those are not matched examples of these tasks. Retain conservative repo estimates rather than invent a discount to pass the 90-minute gate. The binding ruling approves a $15 execution ceiling per spec, not a claim of predicted cost; stop and escalate before reaching it.

Cold Critic: checkout checks and measure-first runtime evidence have the best bounded ROI; the existing handoff/evidence ledger and blind-first Judge already cover most of ideas334/333. Defer broad AIDE relay, new memory/attention semantics, narrator injection, inference credentials and snapshot-start changes because they need wider design/security/integration work. MCPFS is already assigned; do not repost. Exact disjoint paths do not by themselves override manifest subsystem serialization. Binding ruling 45325 approves exact path-level parallel admission for the checkout pair only. Remove only that broad spec_docs edge; keep all other real dependencies.

Suggested mechanism: use the frozen interface above, exercise positive and adversarial fixtures, obtain blind-first independent review, satisfy exact-head CI, enqueue merge, and verify merged main ancestry. No issue closes until its full original acceptance criteria are met; these are bounded phases only.

## Bounded integration evidence disposition

Evidence card `t_911b069d73f14e74` received a 2026-12-14 bounded-work ruling:
keep the frozen 10 Hz contract, preserve validated real evidence, and defer
60/120 Hz and undefined per-class budget qualification. This does not revise
the v1 schema, workload matrix or original idea acceptance criteria.
[Observed evidence](../../evidence/step-cost/README.md) records the partial
result and limitations. The idea and #373 stay open; no snapshot implementation
is authorized by this observation.

## Decision & Outcome

Approved (`approve_build`) by `vetter:9711f6ae-3eb9-4384-8589-22494165a320`: Binding ruling card comment45325: approve_both_parallel; $15/spec ceiling; independent review and CI required.

## Evidence & Outcome

Both slices shipped: probe PRs #521 #787; offline report PRs #519 #1135; 10 Hz evidence PR #839. #373 stays open (60/120 Hz and class budgets deferred).

- Actuals: `cost unknown` · `33.594166666666666m` active (`33.6m` lead) · `3` run(s) · `0` judge revision(s)

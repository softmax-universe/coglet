---
proposal_id: 2026-12-13-offline-structured-event-queries-over-validated-frozen-traces
status: proposed
origin: "scout:repo-cleanup"
subsystem: [rust_runtime, spec_docs]
touched_paths: [crates/coglet-cli/src/main.rs, crates/coglet-cli/src/lib.rs, crates/coglet-cli/src/query.rs, crates/coglet-cli/tests/query.rs, docs/trace-query.md]
patch_kind: capability
critic_verdict: self_anchored
requires_human_choice: false
created: 2026-12-13
estimate:
  slices: 1
  cost_usd_p50: 3.5
  cost_usd_p90: 9.0
  active_work_minutes_p50: 500.375167
  active_work_minutes_p90: 989.845833
  wall_minutes_p50: 500.4
  wall_minutes_p90: 989.9
  runs_p50: 25
  runs_p90: 53
  judge_revisions_p50: 0.0
  judge_revisions_p90: 0.0
  basis: historical (7 repo samples)
  api_cost_source: prior
self_anchored: true
escalated_to_inbox: true
escalated_at: "2026-12-13T23:00:07+00:00"
idempotency_key: "repopt:proposal:human:f54588206fd68e320bd0be89bdde1bf5eab795d66127d3f61c7584f6f95a7b94"
human_authority_reason: "critic_verdict is 'self_anchored' (self-anchored fast path requires scout:* origin, non-empty touched_paths when protected_paths are configured, base-rate estimate within auto_approve_limits, and no protected_paths overlap); cost_usd_p90 must be a finite nonnegative API cost; active_work_minutes_p90 (989.845833m) exceeds max_active_work_minutes_p90 (120.0m)"
---

# Offline structured event queries over validated frozen traces

Source idea: [PRO-LONG programmatic journal queries](../../ideas/prolong-programmatic-journal-and-explicit-state.md), design item 1 only. Port the idea, not external code. Do not close the original idea: guest-scoped queries and compact explicit state remain unimplemented by this slice.

## 0. Offer Brief

1. Problem & payoff: existing `coglet inspect` exposes run metadata but not historical observations. Add one deterministic offline command to locate exact events without hand-editing a trace or opening a live database.
2. Mechanism & non-goals: read one local frozen JSON trace through existing capped regular-file reading; validate the entire trace through unchanged `Runtime::import_trace`; filter recorded events, retaining provenance. No guest capability, security policy, ABI/wire/schema, runtime, provider, live service, or credential changes.
3. Calibration: `repopt propose new --origin scout:repo-cleanup --self-anchor` returned seven unmatched repository samples, API-cost prior $3.5/$9 p50/p90 and active work 500.4/989.8 minutes (wall 500.4/989.9). These broad historical samples are not matched evidence for this CLI slice. Preserve them rather than invent a discount. The wall p90 exceeds the manifest's 90-minute auto-approval cap; no authority is claimed to bypass it. Maximum changed LOC is 1500; expected 850–1200. No external service/inference spend or new dependency is required by the feature.
4. Routing outcome (2026-12-13): `repopt propose route --json` returned `escalate_inbox`, but `promoter_card_id: null` and `ask_id: null`: no Inbox delivery or approval occurred. Exact reasons: self-anchored fast path is ineligible; API cost p90 is not accepted as measured finite API-cost evidence (`api_cost_source: prior`, zero API-cost samples); active-work p90 989.845833 minutes exceeds the effective 120-minute cap. The manifest also documents a 90-minute wall cap. No builder admitted and no decomposition attempted. The route command stamped escalation metadata locally only. Preserve these estimates; a policy-authorized ruling or genuinely matched calibration is necessary before builder admission. Do not create critic/promoter/judge/proof/watcher cards or impersonate approval.

## 1. Problem & Measurable Target

Inspection at main `20229761b8bbf3e53e3c1b74c67610175ad881ae`:

- `crates/coglet-cli/src/main.rs:60–69` offers replay/inspect/list but no event-query command.
- `crates/coglet-cli/src/lib.rs:403–407` validates then returns metadata only.
- `crates/coglet-trace/src/lib.rs:29–43,130–155` queries archive index metadata, not historical event contents.
- `crates/coglet-runtime/src/trace.rs:490–515` already imports/validates without guest execution, dispatch, or live lookup and rejects private guest-read archives. Reuse unchanged, including before returning zero matches.
- `crates/coglet-cli/src/lib.rs:22–63` already caps reads at 64 MiB and rejects nonregular files/symlinks on Unix. Reuse unchanged.

Target: one supported CLI call returns exact recorded event objects, stable provenance, full-match counts and bounded rows from a 1000-step trace. Query execution requires neither a daemon/package nor network/provider access; validation cost is included and no unmeasured latency guarantee is asserted.

Deduplication: the four active specs own FSF factory/memory, runtime step-cost measurement, checkout-health/spine and MCPFS catalog/ingest respectively, not these five leaf paths. `agent-dev-control-and-ai-log.md` overlaps in diagnostic motivation, but this slice does not reconstruct prompts/replies/spend or add dev control/MCP. WAL export is not selected: `crates/coglet-cli/src/backup.rs:212–230,307–336` already has quiescence locking and SQLite online backup. The two `passed` ideas (Cornet capsules and Git cell mail) are not revived; no new coordination/control plane is introduced. Open PR724's runtime reorganization touches no owned path; do not edit its runtime files even if paths move after merge.

## 2. Black-Box Behavioral Contract & Edge Cases

Required invariant: `coglet query TRACE [--from-step N] [--to-step N] [--kind KIND] [--source SOURCE] [--contains TEXT] [--limit N] [--counts-only]` is local and read-only. All filters combine with AND. Steps are actual recorded step numbers, inclusive, not array indexes. Kind/source use exact string equality. Contains uses literal case-sensitive Unicode substring of compact JSON serialization of the event (serde_json default deterministic object-key order); no regex/SQL/shell/JSONPath. No filter means all recorded events. Query only `records[].events[]`, not calls, trailing-boundary metadata, live handles, blobs or other files.

Success prints exactly one JSON object plus newline with keys `trace_id`, `coglet`, `matched_events`, `returned_events`, `truncated`, `counts_by_kind`, `rows`. Counts cover all matches, not just the returned page. Counts-by-kind keys are exact recorded kind strings. Rows are in original record/event order and contain `step`, `record_hash` (copied exactly from that record's existing `record_hash` field), `event_index` (zero-based within that record), and `event` (the exact parsed event JSON value, no summary or field loss). Trace/coglet identity is from the validated archive. If the validated format lacks a claimed identity field, stop and report the mismatch rather than synthesizing a hash/identity. Do not change the archive schema.

Default limit 100; allowed limits 1–1000. A lower-bound above the upper-bound, negative/overflowing step, invalid limit, unknown flag, malformed input or invalid archive fails nonzero with a diagnostic on stderr and no success JSON on stdout. Zero matches is valid with empty rows/counts, zero totals and `truncated: false`. `--counts-only` returns empty rows, `returned_events: 0`, `truncated: false` and full counts; intentionally omitting rows is not row-limit truncation. Otherwise truncated means matching rows were omitted by the row limit. Buffer the result and reject any successful JSON encoding exceeding 4 MiB rather than emit partial output or trim events.

The entire archive must pass the existing importer before filtering or count-only results, even when a filter would exclude corrupt records/blobs. Preserve its version/private-archive refusals; do not introduce any alternate permissive parser/validator. Reject inputs over the existing 64 MiB cap and nonregular/symlink input via existing reader. Query never replays guest code, starts a process, resolves references, accesses databases, creates sidecars or modifies input.

Non-goals: no Wasm/Router query surface, explicit-state slot, live trace export, namespace authorization, credentials, guest-read private replay, remote/MCP API, full AI-log reconstruction, index/cache service, schema/codegen/ABI changes, `apps/softmax-mac`, or PR724 runtime reorganization. No protected paths or workflow edits. If implementation needs an extra owned path or >1500 changed LOC, stop and return a smaller plan rather than expanding scope.

## 3. Executable Acceptance / Blind-Check Command

Suggested mechanism: a new black-box integration suite spawns the real `coglet` binary. Build/run a minimal fixture using the established pattern in `crates/coglet-cli/tests/cli.rs:27–115`; verify the generated trace with existing inspect before querying. Fixture generation may use the daemon; query itself must not. Tests must assert observable output, not invoke the proposed query implementation as their oracle.

- Positive: a 1000-step trace with distinguishable valid events, multiple sources/kinds and Unicode content. Compare every returned event/provenance to the original validated trace; test individual/combined filters, inclusive endpoints, exact source/kind equality, literal metacharacters, Unicode, zero matches and identical bytes on repeated runs.
- Bounds/counts: default 100 and explicit 1/1000, full-set kind counts despite truncation, counts-only, invalid 0/1001 and range/numeric errors. A valid event whose result exceeds 4 MiB must refuse rather than emit partial JSON; keep fixture input within the importer’s valid budgets.
- Adversarial: corrupt an unselected record, required blob, or final hash and query a disjoint range/zero-match filter/counts-only. All must fail without success output. Reject malformed JSON, unsupported/private guest-read version, oversized input, symlink and nonregular inputs (Unix); preserve existing importer refusals.
- Offline/read-only: execute query with empty PATH, no daemon argument, isolated current directory and explicit trace path. Hash input and snapshot directory entries before/after; assert unchanged input and no files. Do not claim empty PATH alone proves absence of network: independently cold-review the query path for subprocess/network/database calls.

Builder acceptance on clean checkout:

```sh
cargo build --locked -p coglet-runtime --features native-engine --bin cogletd
cargo test --locked -p coglet-cli --test query
cargo test --locked -p coglet-cli
python3 scripts/check_structure.py
python3 scripts/check-assets.py
```

Honor current repository full CI, offline Markdown links and effective branch/ruleset policy as well; no new workflow is necessary. Test fixtures/builds are not performed by this read-only Scout and no test success is claimed here.

## 4. Subsystem Touch-Set

Exactly five builder-owned leaf paths:

- `crates/coglet-cli/src/main.rs` — command options and dispatch only.
- `crates/coglet-cli/src/lib.rs` — module export/minimal wiring only.
- `crates/coglet-cli/src/query.rs` — new validated event filtering/reporting.
- `crates/coglet-cli/tests/query.rs` — real-binary positive/adversarial tests.
- `docs/trace-query.md` — standalone CLI contract/examples linked to existing canonical docs.

Subsystems: rust_runtime, spec_docs. No shared manifests, workflows, lockfiles, frozen spec, runtime implementation or CI baseline edits. The Scout owns this proposed specification only. Builder max 1500 changed LOC including tests/docs, preferably <=1200. Refresh collision/readback before editing; do not invent broad subsystem serialization prerequisites when owned leaves are disjoint. No lane-cap change.

## 5. Decomposition Slices

| # | Slice | Subsystems | Depends on | Paths | Done when |
| --- | --- | --- | --- | --- | --- |
| 1 | Add offline validated trace event query with real-binary tests and CLI documentation; own review, CI and queue landing | rust_runtime, spec_docs | none | crates/coglet-cli/src/main.rs, crates/coglet-cli/src/lib.rs, crates/coglet-cli/src/query.rs, crates/coglet-cli/tests/query.rs, docs/trace-query.md | Positive/adversarial tests pass; <=1500 changed LOC; one independent inline cold review resolved; exact-head CI passes on healthy main; PR merged through queue and merged SHA verified |

Required invariant: one builder owns the entire PR lifecycle, including obtaining one inline independent blind-first cold review (not a separate child card), resolving findings, CI and merge-queue landing. No critic/promoter/judge/proof children or timer watchers. A reviewer verdict is not merge permission. Run `repopt pr-verdict . --pr N --json` before treating red CI as introduced failure; inherited-only waits for main health, never waives checks. Non-fix landing requires healthy main and repository-required exact-head checks. Do not close builder on an unmerged draft. Suggested mechanism: native typed PR/merge-queue waits on the same builder if needed, with bounded deadlines. No deploy/release prerequisites or spend authorization is part of this slice.

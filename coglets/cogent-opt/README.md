# Optimizer telemetry

Behavior change: each wake reads the **host-owned** `/logs/turn_log.jsonl`
rolling tail on this optimizer's own coglet. The native uploader must target
that same owned coglet. No network client, token, alternate owner's mount, or
client transport is added here. The host authenticates the member and exact
owned destination before committing native records; the guest never accepts
native records from arbitrary events. Missing/unreadable streams are unavailable,
not zero successful turns. Existing authorized `cogent_opt.observe` messages
continue to work unchanged.

The native reader accepts only the closed native `turn_log` schema plus the
host-assigned positive `seq`: route, outcome (`ok`, `error`, `cancelled`,
`timeout`), unsigned 32-bit ms/prep_ms, cogent, optional cogent_sync, at most 64 steps (tool, nullable
error, ms), app_version and extension_version. Code fields are 1–64 lowercase
ASCII letters/digits/`_.-`; versions start with a digit. Preparation cannot
exceed total latency. Unknown fields and raw content are rejected. Native `ok`
is deliberately normalized to observer `done`; tool errors still prevent
success. No raw local conversation-log files are read.

Input is capped at the host's 256 KiB rolling tail. Complete lines only are
processed. The persisted high-water sequence skips replay after restart;
sequence gaps are counted (including an initially truncated tail). This does
not deduplicate client HTTP retries which the host has assigned distinct
sequences. Sequence reset requires a new coglet, not silent cursor reset.
Observations remain capped at 128. `native_coverage` journal records report
stream presence, ingestion freshness, accepted records, gaps and the lines
rejected in the current tail, once a
stream has been seen. Unchanged coverage repeats every twelve audit intervals.
Native records have **no turn timestamp**: ingestion freshness does not prove
original turn age. Turn age, prompt bytes, model rounds, reply class and heard
shape are explicitly unavailable, as is cogent synchronization while no held
observation carries `cogent_sync`. A replay does not
refresh ingestion time. Audit, helper diagnosis and patch baselines use only
observations from the last two audit intervals of logical time, never future
ones; there is no stale baseline fallback. This is sampled source coverage, not all-app coverage.

## Latency findings

An audit of at least three recent turns with a p50 above 3000ms files one
`coglet` latency finding with p50, p95, p50 preparation time and the turn count.
Two or more `cogent_sync: "late"` turns file the separate catch-up finding.

## Structured audit summaries

The deterministic parent producer and exact permitted invocation are documented in
[parent audit reports](../../surfaces/browser-runtime/guests/audit-summary.md).
It uses the existing authenticated router transport and configured child only;
source changes do not install either stored guest.

`cogent_opt.audit_summary` is accepted only as a host-authenticated router
message from the existing parent/observer allowlist. Direct `Input::Event`
payloads cannot assert sender authority. The body is closed:

```json
{"owner":"/user/example/cogent/main","seq":1,"measured_turns":0,"covered_sources":0,"unavailable_metrics":["turn_age"],"patches_verified":0,"patches_unverified":0,"scheduled_receipts":0}
```

`owner` must exactly match configured parent; `seq` must exceed the persisted
summary cursor. Counts are unsigned (turns u32, other counts u16).
`unavailable_metrics` has at most six enum values: `turn_age`, `prompt_bytes`,
`model_rounds`, `reply_class`, `heard_shape`, `cogent_sync`. Nothing free-form is
copied to the journal. Accepted summaries go through `journal::record` and
appear in both runtime logs and bounded `recent_journal` readback. Summary
counts are the authorized observer's report, not independently verified patch
or scheduling outcomes, and never mutate observations, patches or cards.

Verification: `cargo test --locked -p coglet-cogent-opt` exercises native schema,
replay/restart, missing streams, stale baselines, wrong sender/owner, direct-event
spoof refusal and structured journal readback with local fixtures only.

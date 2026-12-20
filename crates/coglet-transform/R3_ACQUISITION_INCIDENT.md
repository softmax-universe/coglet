# R3 acquisition incident: diagnostic mitigation, not qualification

Owner: `t_db881e7bdc584632`. Original Stage2 consumer:
`t_01a21c4b5645783f` (remains NOT Stage2PASS).

## Exact observed failure and pass

- Required rust workflow run `46705817979`, merge-group source
  `85e7c3909b4c367da783282ed173ca4308610d36`, attempt 1:
  `transform-publication` job `142855322616` failed.
- Exact test: `r3::live::protected_r3_configuration_publishes_from_real_ci`.
  `crates/coglet-hub/tests/build/r3_live.rs:164`: `make(config)` returned
  `Denied`. Result: 18 passed, 1 failed, zero ignored/filtered.
- The same source, attempt 2, `transform-publication` job `142953768991`,
  succeeded. This does not establish whole-workflow success or landing.
- Sibling group `3d40e332576fdf7494be296d8fc308596f221211`, rust run
  `46705816281`, attempt 1, succeeded with identical affected R3 source.

URLs:
- https://github.com/softmax-universe/coglet/actions/runs/46705817979/attempts/1
- https://github.com/softmax-universe/coglet/actions/runs/46705817979/attempts/2
- https://github.com/softmax-universe/coglet/actions/runs/46705816281

The original consumer retained raw failure logs in its portable evidence bundle:
`s3://hermes-worker-archives-767406518141/scratch-archives/t_01a21c4b5645783f-envelopes/stage2-current-checkpoint-85e7c390.tar.gz`
with reported SHA256
`67b1a391175e57d071de40b48fa0bad0b38fb059bca36d3d9c5f5a5e0c4b92a3`.
This incident owner independently downloaded GitHub attempt-1 metadata and logs;
the consumer bundle itself is a separate reported receipt, not reverified here.

## Known gap, and what this patch does

Historical root cause is UNKNOWN. `R3Config::load` flattened acquisition and
verification failures to `Denied`, and the protected GitHub client discarded
stderr. The old failure cannot distinguish transport, identity, artifact, or
other refusal. A successful later request does not prove a transient network or
rate-limit cause.

The patch preserves the same refusal and adds only best-effort local diagnostics:
fixed acquisition operation, numeric exit status or fixed failure label, and
fixed qualification stage/class. It never prints child stdout/stderr, client
paths, request URLs/arguments, environment, or issuer secrets. No retry, fallback,
cache, source pin, acceptance rule, public error/API, wire or ABI changes.
Logging errors are ignored; they cannot change refusal into success or a panic.

The deterministic regression executes the production fetch path with a protected
local test client that emits secret sentinels and exits 1. It verifies Transport
refusal, one invocation (no retry), operation/exit diagnostics, and no sentinel
leakage. This reproduces an acquisition fault and the diagnostic gap, NOT the
unknown original hosted cause. All previous tests remain in the exact inventory.

## Bounded client failure classification

A failed trusted client now drains stderr concurrently, retaining at most 16 KiB
in memory and discarding the rest. Raw stderr is never printed or persisted.
The existing operation/exit and Transport refusal are unchanged. On non-success
exit only, a second fixed-label line reports `class=` and `stderr=`. The parser
recognizes exactly one `gh: ... (HTTP ddd)` line (optional CRLF, ASCII 100–599),
then maps to an allowlist: http-401/403/404/410/429/500/502/503/504/other. Ambiguous,
malformed or truncated input gives unknown. A 403 label is NOT a rate-limit claim.
These are client-reported text labels, not independently verified HTTP causes.
Real gh formatting is not assumed; non-matching text honestly yields unknown.
`stderr=empty|present|truncated|read-error|timeout|panic|unavailable` distinguishes
missing diagnostic text from an unrecognized message without exposing it.
Success stderr has no effect on acceptance or output bytes. No retries are added.

The drain starts immediately after spawn and keeps draining after its retention
bound. Failure collection waits at most two seconds: inherited stderr writers
cannot introduce an unbounded join. Successful fetches do not wait on diagnostic
collection. A reader may remain detached until an inherited writer closes; this
is a documented bounded-memory diagnostic limitation, not a qualification bypass.
Thread startup failure kills/reaps the child and refuses. Logging remains best
effort. No command, token, trust/pin, public error, wire or ABI boundary changes.

Tests retain all four existing transform lib tests and add two pure classifier/
drain tests to the exact inventory. The executing client regression covers all
four acquisition stages, secret/token/URL sentinels, non-UTF8, malformed/ambiguous
status text, empty stderr, large/interleaved pipes and exact no-retry call counts.
Its parent watchdog prevents a deadlocked control from hanging indefinitely.
A noisy full successful fetch must retain byte-identical responses and archives
without emitting diagnostics. The new synthetic strings demonstrate parser and
failure handling, NOT the unknown historical hosted cause.

The approved next experiment is at most ONE new opt-in full-authenticated capture,
maximum 20 samples, stop first failure, no retries or retry-to-green. Preserve
all previous failed attempts. Explicit cleanup: test private directories use RAII;
controlled reader threads are released/joined; local unused private build targets
are cleaned after verification; hosted ephemeral runner workspace is discarded
at job teardown. Only fixed-label diagnostics enter logs/artifacts, never raw client
stderr. Archive and independently read back failed evidence before artifact expiry.
No clean sample count automatically resolves the incident. Original Stage2 is
archived under retirement; do not reopen it or infer Stage2PASS.

## Policy and outstanding gates

The same-tree failure/pass meets the general quarantine trigger in AGENTS.md and
`docs/ci-quarantine.md`. The Coglet Orchestrator explicitly dispositioned this
mandatory security/publication gate outside quarantine, while retaining this
owner and the incident OPEN:
https://github.com/softmax-universe/coglet/pull/289#issuecomment-7328909349
That disposition authorized diagnostics landing, not root-cause resolution or
Stage2 qualification. Mandatory zero skips, no quarantine and no retries remain.

### Opt-in recurrence capture

Following the owner's approved finite capture design, `stability` has an opt-in
`workflow_dispatch` input `r3_acquisition`. It is mutually exclusive with
`native_simulator`; neither scheduled nor push-triggered stability invokes it.
The `repeats` input does not affect this mode. Its fixed 20 samples each run the
complete, unfiltered existing `check_r3.py --publication` inventory (including
all protected-file, wrong-head and foreign-issuer negatives and authenticated
acquisition of both pinned native artifacts), then the original x86 runtime.
The arm job independently validates downloaded samples, executes every native
arm runtime, and invokes the original pair aggregator for every sample. Current
publication/runtime names are imported from `check_r3.py`, not duplicated.
Required `rust.yml` remains the sole native component qualification authority;
component tests are neither removed nor needlessly repeated twenty times.

`scripts/ci/r3_capture.py` requires the actual event SHA/run/attempt and a clean
exact checkout. Each invocation uses a fresh directory and original seals.
Publication tokens never reach runtime or aggregation children. Duplicate
publication digests, missing/extra files or samples, skipped reports, wrong
identities, and cross-wired runtime/publication bytes fail closed. Informational
fsynced ledgers are not qualification authority. The first failure ends capture
without retry; prior successes and partial failure bytes are retained, with no
aggregate-complete marker after a failure. No failed result is turned green.

Run the deterministic harness controls with
`python3 scripts/ci/test_r3_capture.py -v`. They are labelled synthetic parser
controls, not live acquisition proof. The opt-in jobs run them as prerequisites;
required jobs are unchanged and do not silently claim to exercise the new tests.
Evidence is uploaded even on failure, named by exact SHA/attempt, retained for
seven days; archive it off-host before expiration or rerunning. Twenty samples
retain roughly 1.5 GB of publication evidence plus runtimes. Existing runners
and stability's serial concurrency group are reused, so a long capture can delay
ordinary stability. Only the first sample has a cold build: warm sequential
samples do not reproduce the original concurrent merge-queue conditions.

Twenty clean samples are bounded recurrence evidence, NOT proof of historical
root cause, NOT an automatic deflaking/closure threshold, and NOT Stage2PASS.
Any recurrence remains a failed run requiring diagnosis; historical cause stays
UNKNOWN unless actual evidence identifies it. Source/run/result ledgers belong
in PR comments or card attachments, not trailing qualification commits.

Still required: establish an honest underlying cause or retain explicit
uncertainty, implement/test any actual deterministic fix, obtain the orchestrator
policy disposition and applicable green stability evidence, execute all existing
mandatory live positive/negative acquisition/artifact checks, obtain independent
exact-head review and required CI, then actual native queue merge. A diagnostics
PR or historical green source is not a landing waiver. This work alone never
completes Stage2 and must not repeat-enqueue PR #277.

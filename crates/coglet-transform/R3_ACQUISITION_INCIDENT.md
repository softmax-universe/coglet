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

## Policy and outstanding gates

The same-tree failure/pass meets AGENTS.md 21–23 and docs/ci-quarantine.md 38–43.
No external-acquisition exemption exists. The Coglet Orchestrator must disposition
the mandated owner/quarantine PR and stability obligations while preserving the
mandatory authenticated `check_r3.py` positive: zero skips, no quarantine, no
retries. This diagnostic patch does not settle or silently exempt that conflict.
Shared CI coordination was requested from the active PR #288 owner:
https://github.com/softmax-universe/coglet/pull/288#issuecomment-7324460914
No workflow or quarantine-policy change is included here.

Still required: establish an honest underlying cause or retain explicit
uncertainty, implement/test any actual deterministic fix, obtain the orchestrator
policy disposition and applicable green stability evidence, execute all existing
mandatory live positive/negative acquisition/artifact checks, obtain independent
exact-head review and required CI, then actual native queue merge. A diagnostics
PR or historical green source is not a landing waiver. This work alone never
completes Stage2 and must not repeat-enqueue PR #277.

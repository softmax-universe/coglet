# Flaky-test quarantine

Required checks gate the merge queue. A test that fails at random there ejects its
PR and restarts every PR queued behind it, so a flaky test must leave the required
path quickly, and must also stay owned until it is fixed.

## The list

`ci/quarantine.toml` lists quarantined tests. Each entry has:

- `id`: for conformance, `<implementation>.<suite>/<case>` exactly as `conformance/run`
  prints it; for Rust, the libtest path in its test binary (`name` or `module::name`),
  matched with `--exact`. libtest has no crate filter, so the id skips that exact name in
  every test binary: use a module path that is unique in the workspace. `stability`
  fails if an id names no test.
- For Python codegen wrappers, `[[python]]` uses the exact unittest discovery id
  (`test_go.GoEmitterTests.test_go_module_tests`). `scripts/ci/python-tests.py`
  fails on unmatched ids and skips only those exact tests; direct unittest/Go
  commands remain unfiltered. Stability repeats held Python tests explicitly.
- `card`: the board card that owns the fix.
- `since`: a TOML date.
- `reason`: what failed and the run where it was seen.

`scripts/ci/quarantine.py check` validates the file; the `conformance` job runs it.

## Where each test runs

| Check | Quarantined tests |
|---|---|
| `rust` and `conformance` (required) | skipped in every `cargo test` step (via `scripts/ci/cargo-test`), every registry or ABI `conformance/run` (`--quarantine`), and codegen discovery (`scripts/ci/python-tests.py`). Other Python unit tests are not covered. |
| `stability` (daily and when the list or checker changes) | validate ownership and expiry |
| `stability` (manual dispatch) | run quarantined tests and the full registry 20 times by default |

`stability` fails when any entry is older than 14 days, so a quarantine cannot be
forgotten.

## When to quarantine

Only a test that failed a required check and passed on the same tree (a merge-queue
ejection, or a red head that is green on rerun). The Coglet Orchestrator files the
owner card and the quarantine PR together. The PR that makes the test deterministic
removes its entry and shows a green `stability` run (dispatch it on the branch).

Do not quarantine a test that fails consistently: that is a real failure.

## Unattributed timeouts and foundation evidence

A timed-out suite without retained named execution is an incomplete failure, not
proof that a particular test is flaky or that infrastructure caused the failure.
A complete same-tree rerun is evidence for that attempt only; it does not erase
the first failure. Retain both attempts and keep the diagnostic owner card until
the evidence-loss defect and policy disposition are recorded. Do not invent an
exact quarantine ID from a missing log, or attribute Linux failures from a
separate macOS reproduction. If named evidence establishes a test failed and
passed on the same tree, the quarantine/owner rule above still applies.

`scripts/ci/check_private_foundation.py` writes each command's raw stdout directly
to `<label>.log` and raw stderr to `<label>.stderr.log` while it runs, including
partial lines and incomplete UTF-8 bytes. The existing always-run foundation
artifact upload retains these files even on failure. Only complete successful
stdout is passed to the unchanged inventory/result validators; stderr, partial
progress and summary counts cannot supply missing outcomes. No tests are skipped,
filtered or normalized by this retention mechanism.

Each command has a 10-minute maximum, with a shared 25-minute foundation budget
(stricter than the existing 45-minute rust-core job limit). Timeout or TERM kills
the command's process group and fails closed, leaving raw files for upload; reap
cleanup is bounded to five seconds. SIGKILL of the checker cannot run cleanup,
but already-written raw files survive and runner orphan cleanup remains required.
Child-internal buffered bytes and destroyed runners cannot be recovered by this
mechanism. A failed repeat removes an old top-level success manifest before any
command starts; raw logs alone never qualify a successful foundation run.
Console output is limited to best-effort nonblocking hints rather than bulk log
replay, so a stalled console consumer cannot hold up command completion. Final
Git metadata commands use the same bounded runner; manifest publication rechecks
the shared deadline. Failure tracebacks go to `checker.failure.log`, not a
potentially blocked stderr consumer; the command still exits nonzero. A failure
also prints one bounded, nonblocking report on the console: the failed tests or
wire case and an excerpt of the error.

## Stress runs are not required checks

Repetition proves stability, so it belongs in `stability`, not in the required jobs,
where 20 repetitions turn a one-in-a-hundred flake into a likely ejection. The
`surface-readiness` stress workflow likewise runs on demand outside the merge queue.

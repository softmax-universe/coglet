# Step 0 Blind-First Judge Bundle — `softmax-universe/coglet` (`31cd89236637a079ff83523782a8f95f6c9b04b6...HEAD`)

> **Unsteered Verification Rule:** Execute the blind-check command and subsystem fast checks, and probe valid, boundary, and refusal inputs **before** reading any author PR description, commit prose, or test comments.

## Target Specification: `docs/face-browser-do-contract.md` — Face browser do: frozen consumer contract

### 1. Problem & Measurable Target
_(not specified)_

### 2. Black-Box Behavioral Contract & Edge Cases
_(not specified)_

## Executable Blind-Check Command (`## 3`)
```sh
python3 scripts/check_structure.py && python3 scripts/ci/quarantine.py check
```

## Subsystem Fast Checks
- **`rust_runtime`** (crates/, Cargo.toml, Cargo.lock, .cargo/, rust-toolchain.toml): `python3 scripts/check_structure.py && cargo test --locked -p coglet-types -p coglet-fs -p coglet-runtime --lib`

## Diff Footprint (`git diff --stat 31cd89236637a079ff83523782a8f95f6c9b04b6...HEAD`)
```text
crates/coglet-hub/README.md                        |  49 +++
 crates/coglet-hub/src/browser_installed_router.rs  |   9 +
 crates/coglet-hub/src/browser_supervisor.rs        | 312 +++++++++++++++++
 crates/coglet-hub/src/browser_supervisor_tests.rs  | 383 +++++++++++++++++++++
 crates/coglet-hub/src/lib.rs                       |   2 +
 crates/coglet-hub/src/operator/socket.rs           |  33 ++
 crates/coglet-hub/src/work_router.rs               |   6 +
 .../coglet-hub/src/work_router/browser_recovery.rs |  59 ++++
 .../coglet-runtime/src/browser_original_control.rs |   6 +
 .../src/browser_provider_signed_tests.rs           |   1 +
 crates/coglet-runtime/src/device.rs                |  31 +-
 .../tests/support/browser_installed_owner_tests.rs |  20 +-
 .../tests/support/browser_installed_setup.rs       |  32 +-
 .../tests/support/browser_installed_supervisor.rs  | 142 ++++++++
 14 files changed, 1071 insertions(+), 14 deletions(-)
```

## Required 3-Axis Judge Output Contract

Evaluate independently and emit the following exact axes in your verdict:
- `AXIS_1_FAITHFUL: PASS | FAIL` — Does behavior satisfy every black-box requirement, edge case, and refusal path without weakening assertions or mocking away the hard part?
- `AXIS_2_IMPACT: PASS | WEAK_EVIDENCE | FAIL` — Does the change produce a concrete, measurable improvement on the stated target proportional to diff complexity?
- `AXIS_3_REPO: PASS | FAIL` — Does the diff respect subsystem touch-sets, path/XSS/timeout safety, runtime dependency invariants, and `.repopt/notes/` updates?
- `OVERALL_VERDICT: APPROVE | REVISE | REJECT`

After issuing your verdict, log ROI telemetry via:
`repopt record-judge --lane coglet --verdict approve|request_changes --pr <N> --cp-url $HERMES_AURORA_CP_URL`

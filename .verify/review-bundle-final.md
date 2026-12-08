# Step 0 Blind-First Judge Bundle — `softmax-universe/coglet` (`09e8c133c2aa800d630526a51345e49ca78a5755...HEAD`)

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
- **`apple_swift`** (sdk/surface-swift/, surfaces/face-mac/, apps/softmax-mac/, Package.swift): `python3 -m unittest discover -s codegen -p test_swift.py -v && swift test --package-path sdk/surface-swift`

## Diff Footprint (`git diff --stat 09e8c133c2aa800d630526a51345e49ca78a5755...HEAD`)
```text
.../coglet-runtime/src/browser_original_control.rs | 386 +++++++++++++++++++++
 .../src/browser_original_control_completion.rs     | 178 ++++++++++
 .../src/browser_original_control_tests.rs          | 293 ++++++++++++++++
 crates/coglet-runtime/src/browser_provider_host.rs |  30 +-
 .../src/browser_provider_host_tests.rs             |   3 +
 .../coglet-runtime/src/browser_provider_native.rs  |   6 +
 .../src/browser_provider_signed_tests.rs           | 120 +++++--
 crates/coglet-runtime/src/device.rs                |  59 ++++
 crates/coglet-runtime/src/execution.rs             |   3 +
 crates/coglet-runtime/src/lib.rs                   |   4 +
 .../support/browser_installed_owner_denial.rs      |  12 +-
 sdk/surface-swift/README.md                        |  60 +++-
 .../NativeBrowserRustControlPeer.swift             | 124 +++++++
 sdk/surface-swift/Tests/NativeControlInterop.swift |  71 ++++
 sdk/surface-swift/check-native-control.py          |  58 ++++
 15 files changed, 1365 insertions(+), 42 deletions(-)
```

## Required 3-Axis Judge Output Contract

Evaluate independently and emit the following exact axes in your verdict:
- `AXIS_1_FAITHFUL: PASS | FAIL` — Does behavior satisfy every black-box requirement, edge case, and refusal path without weakening assertions or mocking away the hard part?
- `AXIS_2_IMPACT: PASS | WEAK_EVIDENCE | FAIL` — Does the change produce a concrete, measurable improvement on the stated target proportional to diff complexity?
- `AXIS_3_REPO: PASS | FAIL` — Does the diff respect subsystem touch-sets, path/XSS/timeout safety, runtime dependency invariants, and `.repopt/notes/` updates?
- `OVERALL_VERDICT: APPROVE | REVISE | REJECT`

After issuing your verdict, log ROI telemetry via:
`repopt record-judge --lane coglet --verdict approve|request_changes --pr <N> --cp-url $HERMES_AURORA_CP_URL`

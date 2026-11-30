# Containing-main source-pin renewal (not stage2 PASS)

## PR248 containing-main follow-up: scoped shadow source

PR248 merged at `cc575f67e23beedc7f50090f151ef77ce55a3936`
on 2026-11-30T08:37:07Z. Exact merge-group workflows all succeeded:
SoftmaxMac46370510915, rust46370510512, docs46370510525,
python46370510697, apple46370510664, go46370510508, conformance46370510506.
They are not substituted with later push runs.

The actual source guard refused 242 selected files against 240 pins.
Independent source audit `sa-0-37bf36b8` APPROVED exactly nine renewals:
root Cargo.toml adds sdk/memory as a member; runtime Cargo.toml adds only a
coglet-trace dev dependency; back_channel.rs/device.rs add device-only local
trace receipt publication; receiver.rs/receiver_control.rs retain optional local
completed_trace custody without changing frozen wire schemas or Runtime.step;
device_lifecycle.rs and new support/shadow_turn.rs/shadow_trace_recovery.rs are
test-only. The driver disables default device features; its actual selected
normal graph remains 70 packages with native-engine only. No provider/adapter
network dependency, host import, WASI, engine or driver change was introduced.
233 other pins and all guard logic/file-selection rules remain unchanged.

Executor: 137 fast tests normal and optimized PASS, no skips; actual source
policy verifies all 242 entries; actual selected normal Cargo graph PASS.
Reviewer could not run the offline graph before dependencies were fetched;
parent fetched the locked driver dependencies and ran the actual graph separately.
This is a bounded source-pin renewal, not stage2 acceptance. Independent exact-head
review, required CI, native queue and containing-source hosted proof remain.
No completed hosted jobs repeated, deployment/capacity or unsafe flags used.

## PR238 containing-main follow-up: test-only source

PR238 actually merged at `33cf97003d7de6379f9efa548bab5e945954d750`.
All seven exact merge-group workflows succeeded: rust46207659512,
conformance46207659566, python46207659499, apple46207659557, go46207659583,
docs46207659585 and SoftmaxMac46207659535. No repeat enqueue was performed.

Actual selected-source guard refused240 selected files against239 pins. Independent
source-delta review `sa-0-6b7be765` APPROVED exactly three entry renewals:
`receiver_tests.rs` adds one test behind receiver's cfg(test) module;
`tests/device_lifecycle.rs` retains both independently merged WAL readiness
witnesses; new `tests/support/wal_readiness.rs` is included only by that integration
test. No production runtime, dispatcher, import, build or guard bytes change.
The237other original pins remain unchanged. Selected-source set now has240 pins.

Executor ran137fast tests normal and optimized, zero skips, the actual70package
native-only selected Cargo graph, and all locked builds (daemon/CLI, actual
sim/native proof, supervisor prepare, static driver, currentUnforgedc8aeece
unforge/bridge). All succeeded. This review is source-delta scope only, not final
stage2 acceptance. Exact-head review/CI/native queue and containing-source proof
remain mandatory; no hosted batches repeated, no historical source relabeling.

## PR237 containing-main follow-up: Darwin interpreter source

PR237 actually merged at `074b955cc3750e653fda2b8853336b95da4236bc`.
All seven exact merge-group workflows succeeded: rust46173168048,
conformance46173167913, python46173168047, apple46173167981, go46173167976,
docs46173167925 and SoftmaxMac46173167917. Push-triggered runs are distinct.

Actual selected-source check on that main refused `source audit file set differs`:
sibling PR236 changed `crates/coglet-engine-wamr/build.rs` and added
`crates/coglet-engine-wamr/tests/darwin_hardened.rs`. Separate source-delta review
`sa-0-3f0050ba` APPROVED renewing exactly those two entries, keeping the other
237 pins unchanged. The upstream pinned C source places the modified MAP_JIT
line only in Apple-arm64's preprocessor branch. Linux's branch is unchanged;
the new test is wholly macOS/interpreter gated. The patch narrows MAP_JIT to
executable mappings, adds no host import or live dispatcher and changes no
manifest/dependency/guard semantics. README.md is not a selected extension.

Renewed build.rs SHA256:
`951355ae2e87835888b5d76c7e21ba2e5a2d9c9b37432f91c0d78be2207a3086`.
Added Darwin test SHA256:
`f8ad94e24ac309d8df907e96a924091671c020040c8acdd4c313b30f5127ce56`.

Executor ran the same normal and optimized unittest commands below: each
137 PASS / zero skips. Actual full source policy verifies239 entries; selected
native-only Cargo graph verifies70 packages. All locked builds succeeded for
cogletd/CLI, sim/native coglet-sandbox-proof, supervisor prepare, static driver,
and selected Unforged c8aeece unforge/bridge. No hosted jobs were repeated.
This is another minimal source-integration renewal, not stage2 acceptance.
It requires independent exact-head review, CI and native queue before the final
containing-source qualification. Original requirements remain unchanged.

## Earlier PR237 renewal (preserved historical evidence)

PR231 merged through the native queue at
`ac269d6480a4421bddceecb2732f048288737a09` on 2026-11-28T16:03:25Z.
Its exact merged-result workflows docs46155469005, go46155468973,
apple-check46155469021, python46155468988, conformance46155468980,
Softmax Mac46155468990 and rust46155469165 succeeded.

## Fail-closed integration check

On containing main, actual `no_effects_policy.check()` refused:
`source audit bytes differ: crates/coglet-types/src/generated.rs`.
The selected file set remains238entries; only this file changed since reviewed
PR231 head8eba41008334ddad66a035e5fd1e51bea7d5ae4e. All237otherpins remain
unchanged. The mismatch comes from the sibling's already-merged presence wire
specification. No generated Rust or runtime code is modified by this renewal.

Independent plan/source reviewer `sa-0-8c608cac` parsed both generated schema
constants and reviewed the Rust delta: ABI/step schema entries are identical;
existing hub method/request/result union items remain in order; additions are
presence data types with encode/decode methods only, no dispatch/live I/O.
Approved renewing only this source entry, preserving guard schema, file selection
and strict verification. Executor independently reproduced these findings with
`verify_main_pin.py`:238pins/237preserved/one renewed;40added presence schema keys;
only six existing hub-union keys changed, all by appending retained items.

Old SHA256: `dbf4e7125781cf7ae4bc4508c7f3679233436e9774fa18c22242a7fe1de8da20`.
New SHA256: `5a2fdebdb0ef88b93b7dd0808cf70a1d90a94bfe28310c64e840fbb92a9e143f`.

## Executed checks

From repository root:

```
uv run --project sim --locked python -m unittest discover -s tests/unforged_proof -v
uv run --project sim --locked python -O -m unittest discover -s tests/unforged_proof -v
python3 tests/unforged_proof/no_effects_closure.py --output ../final-no-effects-closure.json
git diff --check
```

Both test runs:137PASS/0skips. Actual selected Cargo graph:70packages,
runtime native-engine only; graph guard PASS. Actual source policy check verifies
all238entries. Initial plain-system Python failed to import cbor2; that environment
failure is retained, not a regression RED or a PASS.

Locked builds succeeded for cogletd/CLI, static native-only proof driver,
supervisor-only prepare, actual sim/native coglet-sandbox-proof, latest selected
Unforged unforge and bridge. Driver is verified static-pie linked; private
Git2.48.1 retained. These are local containing-source builds, not hosted proof.

No hosted batch rerun, old evidence relabeling, deployment/new capacity, unsafe
sandbox option or live provider/adapter effect. Renewal needs independent
exact-head review, required CI and native queue landing; then final seven-path
containing-source qualification and independent raw audit. Original acceptance
is unchanged; this is NOT stage2PASS.

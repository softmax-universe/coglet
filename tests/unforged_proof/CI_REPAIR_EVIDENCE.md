# PR231 required-CI repairs (not stage2 qualification)

## Standalone visualizer formatter failure after the race repair

Exact `bd72401da3882abd7de62598dc91943ff08206aa` CI run46139662397,
job140964102643 passes the lifecycle step and factory qualification, then fails
at `tools/visualizer/check-native.sh`'s FIRST command: standalone visualizer
`cargo fmt --check`. Chromium tests did not run in that failed CI step.
Root workspace fmt excludes that manifest; its success was not this check.

Local standalone fmt reproduced EXIT1 before repair. Applied only rustfmt to
visualizer `src/lib.rs` and `src/main.rs`; verified each complete resulting file
byte-for-byte against rustfmt of the reviewed HEAD version. Besides whitespace,
rustfmt orders module/import declarations and adds trailing commas/braces;
independent plan/diff review sa-0-8cc29124 found no behavioral change.

Renewed only five source-pin entries: these two visualizer files, the prior
reviewed device_lifecycle test change, and its two new WAL-test/support files.
The selection policy/schema is unchanged, every other pin retained. Actual
`no_effects_policy.check()` verifies all238selected files (previous236pins lacked
the two new tests); no blanket source-review or operator-boolean waiver.

Actual local commands/results after repair:
- `uv run --no-project --with cmake --with ninja bash tools/visualizer/check-native.sh`:
  EXIT0, standalone fmt/clippy/release build and **17native/Chromium tests PASS**,
  no skips (pytest37.98s). Complete log retained in task workspace.
- `uv run --project sim --locked python -m unittest discover -s tests/unforged_proof -p 'test_*.py'`:
  137PASS; identical command with `python -O`:137PASS.
- Selected normal Cargo graph verifier: PASS70packages/native-engine-only runtime,
  no forbidden live transport packages; graph is not universal no-effects proof.
- Root fmt, standalone fmt and `git diff --check`:EXIT0.

No runtime implementation, effects, sandbox, CI-workflow or frozen-contract
change. No historical hosted evidence rerun/relabel, new capacity or deployment.
This substantive formatting repair is not an unmodified-tree CI rerun waiver;
new exact-head CI and independent review remain required before native queue.
Final containing-main hosted acceptance is still incomplete. Reversal: revert
this narrow formatting/pin/document change, restoring the deterministic fmt fail.

## Earlier lifecycle race repair

The exact reviewed head `40f95304339c89387321f3d2168260bec99ad1f4`
failed `installed_push_crash_reconciles_exactly_once` in native `rust-core`
job140938694872, run46131375899. Aggregate rust job140957426680 also failed.
No enqueue or hosted qualification was performed on that red head.

Full public job logs contained complete before/after WAL arrays. Independent
read-only diagnosis sa-0-aad6a7bf decoded them with existing locked sim cbor2;
the executor reran the complete semantic-diff assertions. Before:38689bytes,
3frames. After:55621bytes,4frames, exact before-prefix retained. The appended
frame changed only `managed.code_pending` true→false plus hashchain metadata;
journal remained null, operation receipts unchanged, code-revision segments1→1.
This is legitimate fence cleanup, not a duplicate code-update effect.

`finish_installed_pushes` synchronizes the fence on the iteration AFTER the
terminal SQL receipt becomes visible. The old test used receipt visibility as
its WAL baseline barrier. Runtime and this test were unchanged against main.
No same-configuration unmodified-tree passing rerun was used to waive this red.

## Narrow plan and retained coverage

Plan review sa-0-3e0fc804 APPROVE required rejecting partial copied tails and
returning exactly the validated capture, rather than rereading live WAL afterward.
Only tests change. Existing DurableStore validates a disposable copied WAL;
recovery truncation must not shorten it, and code_pending must be exactly false.
The timeout remains bounded15s; the original raw-byte equality after retry,
terminal receipt and single-segment checks remain unchanged. No runtime ordering,
effects, frozen contract, source-closure policy, scheduler, or CI workflow changes.
Reversal: revert this test-only commit, restoring the diagnosed test race.

Pre-edit inventory: existing76 device_lifecycle tests and137 stage2 fast cases.
Added separate two-test `wal_snapshot` target. Existing tests not removed/skipped.
Initial regression invocation was blocked by missing cmake (not RED evidence).
User-space `uv run --no-project --with cmake --with ninja` supplied build tools;
then regression compile genuinely failed missing support/wal_snapshot.rs before
implementation. This is missing-module RED, not a claimed deterministic original
CI-race reproduction. Complete CI arrays provide the original observed failure.

## Real local results

- `cargo test --test integration --locked -p coglet-runtime `:2PASS after helper. -- wal_snapshot::
  Tests cover pending/missing/null/nonboolean refusal, exact settled capture,
  partial headers and bodies after a settled frame, bad checksum, permanent-fence
  timeout and successful exact capture while the original WAL remains locked.
- `cargo test --test device --locked -p coglet-runtime --features native-engine  device_lifecycle::installed_push_crash_reconciles_exactly_once -- --exact --test-threads=1`:1PASS,68.06s.
- Same command selecting
  `hub_receipt_cogletd_sigkill_recovers_original_scope_and_no_duplicate_install`:
  1PASS (the shared-helper sibling remains unchanged).
- `cargo clippy --locked -p coglet-runtime --features native-engine --test wal_snapshot --test device_lifecycle -- -D warnings`:EXIT0.
- `cargo fmt --all -- --check` and `git diff --check`:EXIT0.
- `uv run --project sim --locked python -m unittest discover -s tests/unforged_proof -q`:137PASS.

Cargo invocations used uv-supplied cmake/ninja. Full exact-head hosted CI,
independent code review, native queue/main merge and containing-main seven-case
hosted proof remain required. No stage2 PASS or historical-green waiver.

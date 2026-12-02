# Exact-e0ad qualifier recovery and M1 correction

Original acceptance remains OPEN; PR235 DRAFT/no merge/deploy. Sole writer unchanged.
Observed on hermes-worker-a3, 2026-11-30T01:39Z. Source repair `864e48dc5065a191127589814f00f6127e999d46`, parent `e0ad7240a48a9ac7f5af223ffe0cea3ef29dc945`. Raw files and SHA256SUMS: `ci-e0ad/`; machine-parsed summary accounting: index.json. Counts below are test-summary totals, not deduplicated unique cases (subprocess children may also emit summaries).

## Retired qualifier (not a wait)

Read back original terminal/status/consumers and confirmed original PIDs2150471/2150511/2197413 absent. Terminal exit101 at2026-11-29T23:40:02Z. No process killed/restarted to manufacture completion. Preserved terminal hash0ffe8bbaa15d9cf61a34ebe9c8d272647274c2f149c668190ae55faedb11d7f8 and consumers hashde07cd2675acec28e3c07a5b29c5c3cb2624713a51554b65c81f668f294fb1fa.

The terminal producer completed BOTH transform bins, full proto190PASS/1helperignored, full default runtime421PASS/3ignored (includes selected child output), mock48PASS, apppeer28PASS, common installed+tail50 EACH reference/mock. Consumers220PASS/2FAIL/4ignored exit101. Strict Clippy/native package/fmt/diff after consumers DID NOT RUN in that producer. Complete commands/features/start/end/host/SHA/hash retained in terminal.json. No claim that these are new final-head results.

## CLI prerequisite correction, not a production repair

The qualifier ran the default-runtime package before consumers. That leaves a standalone `target/debug/cogletd` without native-engine. Native-engine in the CLI library dependency does not rebuild that external binary. The retained sandbox error explicitly says `sandbox requires native-engine; no mock fallback`; retained original deploy02020202020202020202020202020202 is QUEUED, not APPLIED, and printed daemon stderr is empty. Neither was relabeled success or diagnosed as a product deadlock.

Built the genuine executable explicitly:
`cargo build --locked -j2 -p coglet-runtime --features native-engine --bin cogletd` exit0. Selected binary SHA256ccf644cf9ee547e0ec87e44f81d9971e83c932f0bb6567a8fe3f04664a288753. With no receiver/source change, both formerly failing named cases passed, one executed case each:
- `cargo test --locked -j2 -p coglet-cli --test cli cli_build_run_replay_equal_hash_list_and_inspect -- --exact --nocapture` exit0; actual log import/nonzero guest compute and independent replay/hash assertions retained.
- `cargo test --locked -j2 -p coglet-cli --test operator cli_attach_actual_daemon_sigkill_restart_original_results_and_cursor -- --exact --nocapture` exit0/30.79s; actual same-ID deployment retry, SIGKILL/original WAL, native code hash/compute, paused restart, retained original read/tail, cursor and credit/cancellation checks unchanged.

Then FULL affected consumers command identical to failed qualifier, RUST_TEST_THREADS=1: `cargo test --locked -j2 -p coglet-cli -p coglet-hub -p coglet-llm -p coglet-fast-loop -p coglet-memory --no-fail-fast` exit0,222PASS/0FAIL/4ignored. Legitimate root-peer helpers2/native daemon saga1/paid live provider1 remain ignored here; explicit native saga/helper qualification remains a final gate. No operation ID changed, timeout inflated, mock fallback restored, queued state treated as applied, or receiver authority changed. The old failed TempDir SQL/WAL was not preserved and cannot be retrospectively inspected; retained wire output plus unchanged-case native prerequisite correction is the evidence, not invented original-state readback.

## Actual current hosted failure and RED/GREEN

Retrieved job141538208391 of rust run46323320851 directly via `gh api --allow-escape-sequences .../jobs/141538208391/logs`. Its failed M1 hello_coglet offers retired0.1 and receives unsupported_version. Local release named test reproduced0PASS/1FAIL, exit101. Source correction negotiates supported2.0, explicitly retains valid-invite0.1 refusal and proves same invite remains usable; missing-invite control now asserts precise unauthenticated. Existing guest execution/health/revoke controls remain.

Interim local full M1 failed due to missing prepared guest and an initially over-specific wrong permission_denied expectation; preserved e0ad-m1-green.log, not erased. First script attempt failed missing wasm32-unknown-unknown target, also retained. Provisioned target with rustup; executed repository `tests/m1/run.sh` with RUST_TEST_THREADS=1/CARGO_BUILD_JOBS=2: real echo compilation+qualification, release M1 FULL4PASS and release native compiled-echo socket1PASS, exit0. No production clocks or semantics changed.

`cargo clippy --locked -j2 -p coglet-runtime --features m1-tests --test m1 -- -D warnings`, fmt and diff checks exit0. Separate-session sa-0-689e546c independently reviewed exact864e48d vs e0ad, APPROVE/no blocking findings; read-only/no competing build. This is scoped correction review, NOT whole-card approval.

Current exact-e0ad PR snapshot: Apple/Apple-runtime/macOS/factory SUCCESS; rust-core and aggregate rust FAILURE from M1. Old ENOSPC is historical, not a current outage. Other passing checks do not clear rust. New published head needs fresh required checks and genuine same-head/same-run native transform pair; neither027 nor e0ad artifacts qualify the new checkout.

## One next gate

Freeze the published correction/evidence head under one serial qualifier, explicitly rebuild native cogletd after any default package gate and before consumers, and finish original E inventories. Unfiltered workspace requires genuine exact-head paired transform artifacts; complete default/native runtime packages with explicit helper accounting, common reference+mock, encrypted deploy/actual native daemon saga/restart/tail/changed-Wasm/tamper, strict Clippy/fmt/diff and required hosted checks remain. Preserve7200s native external watchdog without manual repeat interruption. Whole-card exact-final independent review, merge queue, terminal main ancestry and owner notification remain OPEN. No original requirement/C2 ruling/downstream edge/budget/authority changed.

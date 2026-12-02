# ADR-0031 B3 startup and actual CLI/runtime evidence

Task t_01a2104f04bd501f; PR235 DRAFT / DO NOT MERGE OR DEPLOY.
Source `042157da897e7041d6adc4a7c488d57038bcb326`, parent f2b6ec6e.
Observed on hermes-worker-a2, 2026-11-29T07:04:19Z. Original acceptance unchanged.
This is scoped evidence, NOT B3 completion or whole-card approval.

## Delivered

- Router binary accepts explicit protected top-level ObservationPolicy; validates
  service UID, provisions after registrations, and installs/retires active mapping
  digests before binding operator.sock. Missing observation config explicitly
  retires retained mappings. Existing transactional private purge/tombstones stay.
- Config loader opens nofollow/nonblocking, inspects opened inode: service-owned,
  regular, single-link, no group/other permissions, at most1MiB including actual
  bytes. Direct typed closed-object decode rejects duplicate struct fields.
  Existing configuration files now need private permissions; README documents it.
- Four binary startup cases qualify private-file/final-symlink refusal, invalid
  policy refusal, exact signed registration→read-only mapping/scope provisioning,
  and absence-driven retirement before listener/bootstrap exposure.
- Actual CLI subprocess→Unix socket→reference Kernel/Service→encrypted iroh→
  production DeviceHandler. Setup deploys a real locally built/transformed signed
  filesystem patch (fixture profile, NOT qualified H publication), installs/starts,
  then EXPLICIT admin pause/step executes native Wasm
  WASI fd_write to stderr then stdout. Attach performs no implicit control.
- CLI read returns exact stdout; tail returns exact retained canonical JSONL and
  cursor. Original read/tail retries stay unchanged after another explicit real
  native step. Native journal has committed nonzero compute. Runtime records,
  queue and highwater remain identical across attach observations/denial.
- Historical-path negative: earlier stderr is disallowed by actual immutable device
  path policy, latest stdout allowed. Router admits tail, actual runtime fails it
  permission_denied; no private result or runtime state mutation.

## Commands / complete inventories

Both transform binaries rebuilt with `cargo build --locked -j2 -p coglet-transform --bins`.
External native daemon rebuilt with `cargo build --locked -j2 -p coglet-runtime
--features native-engine --bin cogletd`, exit0 ([log](adr0031-attach-042157da/native-daemon-build.log)).

`cargo test --locked -j2 -p coglet-cli -p coglet-hub --no-fail-fast`: exit0,
**184 PASS / 0 FAIL / 3 ignored / 0 filtered, 47 summaries**. All summaries were
aggregated programmatically with jq. [Whole raw log](adr0031-attach-042157da/packages-final.log).
Includes 4 startup and 4 CLI operator cases (two existing deploy/staging, two new
actual attach); existing ignored helpers remain unclaimed by this ordinary run.
This is not full proto/runtime or workspace acceptance.

`cargo clippy --locked -j2 -p coglet-cli -p coglet-hub --all-targets -- -D warnings`:
exit0 ([log](adr0031-attach-042157da/clippy.log)); fmt/diff checks exit0.

## Retained failed experiments (not hidden retries)

- Startup RED:2FAIL/1PASS; binary accepted public config and failed to retire prior
  active mappings. [Raw](adr0031-attach-042157da/startup-red.log). Implemented loader/
  startup wiring; final inventory includes4PASS.
- Initial actual-attach policy requested /code/manifest.json; current read grammar
  correctly rejected it Invalid. Replaced illegal fixture with actual /logs/stdout;
  production path rules unchanged. [Raw](adr0031-attach-042157da/initial-path-rejection.log).
- Initial highwater test incorrectly required deadline failure. The runtime legally
  returned empty success before the floor-rounded local deadline. Corrected oracle
  to permit ONLY exact empty success at original cursor OR terminal deadline failure
  with null result. No deadline raised or production behavior changed. This is a
  finite highwater proof, **not forced cancellation**.
  [Raw](adr0031-attach-042157da/highwater-first-failure.log).
- First full CLI+hub run failed CLI sandbox because the external sibling cogletd
  was stale/non-native (`sandbox requires native-engine; no mock fallback`). Built
  native cogletd and reran the COMPLETE inventory, not a filtered waiver.
  [Raw](adr0031-attach-042157da/packages-first-failure.log).
- Initial alltarget Clippy rejected an8-argument test helper; removed its unused
  manifest parameter. Final strict Clippy passed, no lint suppression.

## Independent scoped review

Separate session `sa-0-0a582d5b`, exact042157da: **APPROVE scoped**. No source edits.
Reviewer independently ran startup4PASS, actual attach2PASS/2filtered, legacy
operator_startup1PASS and serve1PASS, and inspected custody/authority paths.
This is NOT whole-card review, required hosted CI clearance or PR approval.

## Single next gate

B3 actual **daemon/CLI restart cursor continuity and deterministic cancellation**:
use this actual CLI/Kernel setup, real cogletd, original private results and log
cursor across owned process death/reconnect; prove no resampling/implicit guest
work. Force cancellation at a witnessed admission/transport seam, not by assuming
an empty highwater request must time out locally. Current handler tests do not
prove daemon restart; prior standalone native daemon-tail proof remains distinct.
Then unchanged B4 complete proto/runtime default+native inventories, C durable/native
requirements, D Git deletion/locks, E exact-head workspace/hosted CI/full independent
review/native merge queue. Retained hosted failures are not cleared by this delta.

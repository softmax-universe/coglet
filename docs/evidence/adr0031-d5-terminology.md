# ADR-0031 D5a — current manage terminology and device/router guidance

Source `f90456a2703a9509d7371b2e11f066c60229383f` changes current diagnostic/help
text and comments, renames two current-method unit tests, and adds two actual
regressions. Source `0edca69f2b628e9c1a81ff8bad65d6107082ac3e` adds documentation
corrections only; its Rust blobs are identical to f90456a. Base f98baef.

## Delivered scope

- Pending manage work still fences guest delivery; original operation-ID
  collision still refuses install. A new test admits the actual queued write,
  checks both exact diagnostics, reopens the original WAL, applies the same ID,
  and reads committed file bytes without a synthetic ABI trace record.
- The actual Cargo-built cogletd usage path exits2/stderr-only and advertises
  current manage/lifecycle routes rather than removed transfer admission.
- Current runtime device/receipt docs describe original signed patch staging,
  SQL→coordinator→WAL custody, installed WAL-first mirroring, detached queued
  stop and current log cursors. Frozen1.0 CBOR identity is explicitly distinct
  from current router2.0 Git-tree semantics; 2.1 presence stays separately owned.
- Router builder/saga docs now describe protected plain source_tree, patch
  signing/preflight, same-Store final authority and immutable retained artifacts.
  Finite integer-WAT versus authenticated R3, staged/live separation and existing
  stage2-before-stage3/one Unforged adapter/one Store remain distinct.
- Historical receipt/grant strings, signed request/intent/receipt/WAL/SQL bytes,
  producer vectors and frozen conformance inputs are NOT relabeled or moved.

## Actual execution

All commands ran serially on worker-a3. Raw commands, timestamps, source and
terminal results are in [summary.json](adr0031-d5-terminology/summary.json),
with raw logs and SHA256SUMS alongside. Counts below are distinct invocations,
not a full package or summed original-card acceptance claim.

| Source | Command scope | Actual result |
|---|---|---|
| f904 | runtime `--lib -- --test-threads=1`, default |172PASS/0FAIL/0ignored/0filtered |
| f904 | same, native-engine |205PASS/0FAIL/0ignored/0filtered |
| f904 | actual `--test daemon_usage`, each default/native |1PASS EACH/0fail/skip/filter |
| f904 | `--test device_lifecycle manage_`, default |4PASS/0fail/ignore;43filtered |
| f904 | same, native-engine |5PASS/0fail/ignore;73filtered |
| f904 | runtime all-target strict Clippy, default/native |BOTH exit0 |
| 0ed | both transform binaries `cargo build --locked -j2 -p coglet-transform --bins` |exit0 |
| 0ed | hub `--test build` |21PASS/0fail/ignore/filter |
| 0ed | hub `--test operator_saga` |2PASS/0fail/1ignored/0filtered |
| 0ed | hub `--test promotion_admission` |20PASS/0fail/ignore/filter |
| 0ed | explicit ignored real-cogletd saga after native daemon build |1PASS/0fail/ignore;2filtered,exit0 |
| f904,0ed | workspace fmt and diff checks |exit0 |

The explicit command is
`COGLET_TEST_COGLETD=<checkout>/target/debug/cogletd cargo test --locked -j2 -p coglet-hub --test operator_saga operator_cogletd_deploy_running_stop_status -- --ignored --exact`.
It exercises actual native daemon initial deploy/retry/stop/status and restart
with durable stopped state, not changed-Wasm/running-restart qualification.
The preliminary focused collision test also passed before source commit; it is
retained separately and not counted as another exact-head package run.

Separate session `sa-0-22eaf528` APPROVE on exact0ed after static full D5 delta
review; [review boundary](adr0031-d5-terminology/review.md). The earlier f904
review missed an incorrect docs1.0 label; parent repaired it before refreshed
review. Neither review is whole-PR235/original-card approval.

## Remaining acceptance — NOT done

Original forbidden grep is **131 lines across19files, NONEMPTY**, reduced from
retained154. Original historical scope/custody literals, retained vectors and
removed-wire negative tests dominate; see counted per-file map. No concatenated/
encoded literals, deleted negative checks or archive moves were used to green it.
D5b remains semantic representation/control retirement, NOT another stale-text
sweep. Read receipt.rs plus accepted_refs.rs and original grant/expiry/revocation
retention tests before changing disclosure; current patch authority cannot
borrow historical scope. Preserve exact original signed bytes and all negative
coverage. No historical-compatibility acceptance exception is granted.

C2 unsupported uninstall/key-rotation interpretation, previous UNKNOWN pause/
restart/enrollment anomalies, Apple CI diagnosis and original E gates remain
open. Earlier D3b2 fullnative566/default411/consumer391/common50EACH evidence is
retained, not rerun or superseded by these library/filtered counts. Final full
workspace/native packages, cross-architecture real artifacts, required exact-head
hosted CI, independent whole-card approval and merge queue/main ancestry remain
mandatory. PR235 stays DRAFT/no merge/deploy.

Hotspot: `crates/coglet-runtime/src/execution.rs` — sole writer's terminology-only
diagnostic change; shared execution ownership is unchanged. No new worktree,
owner card, authority, alternate store or production fault switch was created.

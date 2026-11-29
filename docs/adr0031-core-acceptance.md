# ADR-0031 core acceptance ledger

Task `t_01a2104f04bd501f`; PR235 DRAFT / DO NOT MERGE OR DEPLOY.
Original acceptance unchanged. Incremental reviews are NOT whole-card approval.

Anchors: receiver/tail33d051f; integration c27c1e6; router15f4d3a;
signed aliases e01c5cc9; grant/install d475461; CLI/mock051cd40;
raw Session d2762f8; store2c2e9ed; receiver c09b5077; mock02b12a5;
common raw wire + typed size fix b09f201; original SQL reopen
`b00c18505d7b6077e81d71a901f969cdd3b68b0e`.
Logs relative to workspace (repo parent); older evidence remains in ledger history.
Crate qualification docs delimit receiver, mock and common preinstall coverage.

## Original requirement → actual evidence → gap

| Requirement | Source / named execution / result | Remaining gap |
|---|---|---|
| Signed patch CAS/generation/paths/encoded cap | NEW b00c185 common neutral Python/OpenSSL/raw-iroh JSON corpus:18 named checks EACH actual DeviceHandler+MockPatchReceiver,0skip; manage-common-{final.log,results.json}; includes replay/base/path/revision/missing-code/forgery/RAW oversize/replacement/immutable receipts + watermark through original handler/SQL reopen | Preinstall subset, shared custody backend; installed CAS/tail/common full suite NOT qualified |
| Raw receiver encoded-size refusal | b09f201 raw_patch_oversize_is_typed_before_handler_and_other_bad_fields_still_reset: cap+1/u64max typed/no handler/quarantine; malformed-other-field resets; exact-cap credit/later valid upload. Full manage_session_boundaries4PASS (manage-common-transport.log) | No actual64MiB upload. Initial raw over-cap RESET exposed/fixed; sender validation remains unchanged |
| Runtime manage/hash/manage_step | d475461 library158/native191 serial PASS, grant-runtime-lib.log/alias-grant-native-lib.log | Full runtime PACKAGE lifecycle44/fault1 conversion; library is not package green |
| Install original staging; installed WAL cuts/audit/receipts | 3990a1d/e7e16fe/d475461; manage_install_iroh default2/native2 PASS (alias-install-final-{default,native}.log): encrypted gen5→real install→successor6→original receipt/reopen/start; original signed aliases; rewritten proof denied before WAL | Mixed legacy root+patch successor; preinstall revoke/cancel/expiry; generation across uninstall/key rotation. Handler reopen is NOT daemon death |
| Logs/tail across death | 33d051f production_daemon_patch_install_native_tail_sigkill_resume_and_later_wasm: actual WASI marker/exact hash/nonzero compute/stable cursor/later guest without another start | Original-ID QUEUED patch SIGKILL; changed-Wasm/tamper cuts; product rotation. Bounded retained stream never drops history |
| Qualified H→signed patch→encrypted deploy | 15f4d3a+successors; NEW both transform bins built/fullhub134PASS/3ignored (manage-common-{transform,hub}.log) | Initial deploy only; installed update fails closed. Synthetic envelope is NOT paired-architecture H qualification |
| Actual daemon restart | Prior native saga1PASS (alias-grant-daemon.log) | Earlier reviewer restart timeout→PASS cause UNKNOWN; no clock relaxation/stability claim |
| source_tree/audit/promotion | 15f4d3a build21+admission20+installation4; fd/no-follow source, audit rollback/capacity | Finite trusted-FS profile; promotion owner t_01a210d847e37090 retains stage3 prepare/dispatch/attestation, single store |
| Aliases/grants/cutoff | d475461 delegation4+grant4; encrypted alias install2/original receipt/WAL; original signed bytes before projection; *_at keys/no-clock canonical-only | Not full alias conformance; no authority/deadline extension/historical rewrite |
| CLI packages/enroll/push | 051cd40 CLI16PASS (consumer-final-packages.log): source_tree/current closed record/manage_step; real run/replay/current2.0 enroll; push/deploy2 real encrypted | attach/manage client absent; unsigned local provenance is operator assertion, not router attestation |
| Mock router+device | 02b12a5 independent preinstall receiver; NEW fullmock42PASS/0ignored. Prior mock-manage-package1-7d88c0d.log and current tool output; common18 above | Dedicated preinstall-only Authority; no install/live status/tail/native/H-build. Local queued seam NOT daemon/SIGKILL/wire admission |
| Store process death/races | 2c2e9ed manage_store_recovery5PASS/1ignored helper explicitly run4 SIGKILL cuts (store-recovery-final-focused.log): original SQL intent/signed bytes/scope/pins/audit/receipt/staged winner; independent writer CAS/non-rewind; expiry rollback | SYNTHETIC executable verifier/data-only Wasm; NOT queued cogletd/native/wire proof. Aligned starts not forced SQL ordering |
| Proto full inventory | NEW b00c185 cargo test --locked -j2 -p coglet-proto --no-fail-fast:136PASS/21FAIL/3ignored exit101,37 top-level summaries (manage-common-proto.log; programmatic manage-common-inventory.json excludes child summaries) | Red ONLY accepted_refs19/git_session_iroh2. Existing failed coverage retained |
| Local proof callers | 051cd40 unsigned build→prepare5→native daemon5 committed/nonzero-compute→independent replay PASS (consumer-helper-smoke.log) | NOT hosted Unforged/fixture recapture; original fixtures unchanged |
| Delete Git/hub0 | Router builder/saga no Git wire; CLI no hub0 dependency; gate/trace/CLI/mock forbidden-pattern search previously empty | Original ALL-crates grep NONEMPTY. Replace historical/runtime consumers before deletion; preserve accepted Git-tree hashing |
| Locks | 02b12a5 eight full locked/offline metadata closures PASS (mock-manage-locks1-7d88c0d.log): root/sim/visualizer/factory/HubTransport/iroh-driver/Unforged driver+prepare | No dependency/lock delta in new subset. Unforged bridge needs absent sibling checkout; repeat after Git dependency removal |
| Current receiver alias subset | c09b5077 runner21PASS/0skip+147 evidence mutants (receiver-final.log); real root patch/install/native stepzero/exact hash/compute/original-WAL; input3/helper6 | Four retired fetch inputs ARCHIVED unchanged; common tail/mock installed corpus absent; earlier pause timeout→PASS cause UNKNOWN |
| Workspace/CI/review/landing | NEW strict proto and native-runtimealltargetClippy, workspacealltargetcheck, fmt/diff PASS (manage-common-{clippy,native-clippy,workspace}.log); actual reference manage_preinstall_iroh1PASS | Full workspace/native PACKAGE/Clippy/crossarch/common conformance/exact-head requiredCI/whole-card review/queue/main ancestry NOT complete |

## Current bounded review / retained failures

Separate exact b00c185 reviewer sa-0-af7691e9 APPROVED after governing spec/source
reads, independently executed common18 EACH+focused4 and failure-report probe.
Parent read back result JSON; logs preserved in workspace/review-common-*.
Earlier b09f201 code review omitted spec reads; neither is whole-card approval.
Initial harness extra hub-end field caused correct reset (harness fixed); raw
oversize exposed actual production reset (fixed by bounded size-only validation
projection, no client relaxation). Missing-binary negative exits1/writes failed
report without passes. Earlier pause/restart anomalies remain UNKNOWN. Hosted
failures on36bd88a remain reported, not successor clearance or a waiver.

## Ordered same-card continuation

1. Common installed/tail corpus and actual mock installed/log producer; preinstall
   shared18 is done, not full conformance. CLI attach, old accepted_refs/git_session
   equivalents and runtime lifecycle controls remain. Reuse current signed patch
   setup; do not redo completed primitive/receiver/mock/preinstall cases.
2. Original-ID queued cogletd SIGKILL/recovery; changed-Wasm/tamper/mixed histories;
   preinstall terminalization/generation persistence BEFORE Git deletion.
3. Delete obsolete Git/hub0, refresh locks, original forbidden grep empty.
4. Full workspace/native package/Clippy/fmt; exact-head requiredCI, independent
   whole-card review, merge queue and verified terminal landing/main ancestry.

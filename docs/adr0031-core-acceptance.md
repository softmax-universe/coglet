# ADR-0031 core acceptance ledger

Task `t_01a2104f04bd501f`; PR235 DRAFT / DO NOT MERGE OR DEPLOY.
Original acceptance unchanged. Incremental reviews are NOT whole-card approval.

Anchors: receiver/tail33d051f; integration c27c1e6; router15f4d3a;
signed aliases e01c5cc9; grant/install d475461; CLI/mock051cd40;
raw Session d2762f8; store2c2e9ed; receiver c09b5077;
mock preinstall `02b12a5c86a6e141c9ffef6acc4cee9f9860d9c9`.
Logs relative to workspace (repo parent). Detailed older evidence remains in
ledger history and runtime/receiver-qualification.md; new mock evidence in
`crates/coglet-mock/manage-qualification.md`.

## Original requirement → actual evidence → gap

| Requirement | Source / named execution / result | Remaining gap |
|---|---|---|
| Signed patch CAS/generation/paths/encoded cap | Primitive/store/transport manage_patch + patches_tests; receiver matrix; mock new4 below | Shared language-neutral reference+mock conflict/replay/path/oversize suite NOT qualified |
| Runtime manage/hash/manage_step | d475461 library158/native191 serial PASS, grant-runtime-lib.log/alias-grant-native-lib.log | Full runtime PACKAGE lifecycle44/fault1 conversion; library is not package green |
| Install original staging; installed WAL cuts/audit/receipts | 3990a1d/e7e16fe/d475461; manage_install_iroh default2/native2 PASS (alias-install-final-{default,native}.log): encrypted gen5→real install→successor6→original receipt/reopen/start; original signed aliases; rewritten proof denied before WAL | Mixed legacy root+patch successor; preinstall revoke/cancel/expiry; generation across uninstall/key rotation. Handler reopen is NOT daemon death |
| Logs/tail across death | 33d051f production_daemon_patch_install_native_tail_sigkill_resume_and_later_wasm: actual WASI marker/exact hash/nonzero compute/stable cursor/later guest without another start | Original-ID QUEUED patch SIGKILL; changed-Wasm/tamper cuts; product rotation. Bounded stream never drops history |
| Qualified H→signed patch→encrypted deploy | 15f4d3a+successors; both transform bins rebuilt; hub134PASS/3ignored (consumer-hub-final2.log) | Initial deploy only; installed update fails closed. Synthetic envelope is NOT paired-architecture H qualification |
| Actual daemon restart | Prior native saga1PASS (alias-grant-daemon.log) | Earlier reviewer restart timeout→PASS cause UNKNOWN; no clock relaxation/stability claim |
| source_tree/audit/promotion | 15f4d3a build21+admission20+installation4; fd/no-follow source, audit rollback/capacity | Finite trusted-FS profile; promotion owner t_01a210d847e37090 retains stage3 prepare/dispatch/attestation, single store |
| Aliases/grants/cutoff | d475461 delegation4+grant4; encrypted alias install2/original receipt/WAL; original signed bytes before projection; *_at keys/no-clock canonical-only | Not full alias conformance; no authority/deadline extension/historical rewrite |
| CLI packages/enroll/push | 051cd40 CLI16PASS (consumer-final-packages.log): source_tree/current closed record/manage_step; real run/replay/current2.0 enroll; push/deploy2 real encrypted | attach/manage client absent; unsigned local provenance is operator assertion, not router attestation |
| Mock router+device | 051cd40 mock38PASS and real encrypted identity negatives; NEW02b12a5 independent preinstall receiver: manage_preinstall4PASS; full package42PASS/0ignored (mock-manage-package1-7d88c0d.log). Multichunk signed code, immutable failed replay/base/path/revision receipts, forgery/no custody, ABI/provenance/manifest negatives, peer revoke, exact receipt/nondisclosure, handler/original-SQL reopen and local queued-ID recovery | Dedicated preinstall-only Authority; no install/live status/tail/native/H-build. Rust tests NOT common black-box conformance. Oversize is client refusal, not raw receiver proof. Local queued seam NOT daemon/SIGKILL/wire admission |
| Raw Session security | d2762f8 manage_session_boundaries3PASS: FIN/trailing/missingFIN/quarantine cleanup; held2 client+receiver slots/full2 reuse; no unary/source polling on typed denial | Callback returns unavailable, not invented applied/queued success; no durable execution admission. Retired fetch has no code-export equivalent |
| Store process death/races | 2c2e9ed manage_store_recovery5PASS/1ignored helper explicitly run4 SIGKILL cuts (store-recovery-final-focused.log): before/after INSERT, before/after terminalCOMMIT. Original SQL intent/bytes/scope/pins/audit/receipt/staged winner; same-ID retry/reopen; independent SQLite writers CAS/non-rewind; expiry rollback | SYNTHETIC executable verifier/data-only Wasm; NOT queued cogletd/native/wire proof. Aligned starts not forced SQL ordering |
| Proto full inventory | prior cargo test --locked -j2 -p coglet-proto --no-fail-fast:135PASS/21FAIL/3ignored exit101,37 top-level summaries (store-recovery-final-proto.log) | Red ONLY accepted_refs19/git_session_iroh2. Existing failed coverage retained; no fresh full inventory |
| Local proof callers | 051cd40 unsigned build→prepare5→native daemon5 committed/nonzero-compute→independent replay PASS (consumer-helper-smoke.log) | NOT hosted Unforged or fixture recapture; original fixtures unchanged |
| Delete Git/hub0 | Router builder/saga no Git wire; CLI no hub0 dependency; gate/trace/CLI/mock forbidden-pattern search previously empty | Original ALL-crates grep NONEMPTY. Replace historical/runtime consumers before deletion; preserve accepted Git-tree hashing |
| Locks | NEW eight full locked/offline metadata closures PASS, mock-manage-locks1-7d88c0d.log: root/sim/visualizer/factory/HubTransport/iroh-driver/Unforged driver+prepare; only root/factory/HubTransport changed | Unforged bridge needs absent sibling checkout; repeat after Git dependency removal |
| Current receiver alias subset | c09b5077 runner21PASS/0skip +147 evidence mutants (receiver-final.log); real root patch/install/native stepzero/exact hash/compute/original-WAL; input3/helper6 | Four retired fetch inputs ARCHIVED unchanged; shared new patch/tail/mock corpus absent; earlier pause timeout→PASS cause UNKNOWN |
| Workspace/CI/review/landing | NEW strict mock alltargetClippy default/allfeatures, workspace alltargetcheck, fmt/diff PASS; actual reference manage_preinstall_iroh1PASS (mock-manage-reference-02b12a5.log) | Full workspace/native PACKAGE/Clippy/crossarch/common conformance/exact-head requiredCI/whole-card review/queue/main ancestry NOT complete |

## Current bounded review / retained failures

02b12a5 separate review sa-0-ab438a30 APPROVED and independently ran mock4;
NOT whole-card approval. Earlier c09b5077 review sa-0-3761b627 approved helper6/
evidence21/147, also scoped only. New mock integration failures fixed: JSON
numeric bridge, absent quarantine dir, parallel fixtures sharing fixed identities
and therefore real peer permits. Distinct fixture device keys fixed the last;
no scheduler limits/timeouts changed. See mock-qualification for boundaries.
Earlier native pause/restart anomalies remain UNKNOWN. Mid-edit receiver checker
failure was not final evidence. Sweepabac0676 reported7 hosted failures on
bd6f579, not successor clearance; no cause/waiver/merge inferred.

## Ordered same-card continuation

1. Common current signed patch/tail language-neutral corpus against both actual
   receivers; new mock preinstall peer exists, but tail/installed peer does not.
   CLI attach, old accepted_refs/git_session equivalents, runtime lifecycle
   controls remain. Do not redo finished root receiver/mock setup.
2. Original-ID queued cogletd SIGKILL/recovery; changed-Wasm/tamper/mixed histories;
   preinstall terminalization/generation persistence BEFORE Git deletion.
3. Delete obsolete Git/hub0, refresh locks, original forbidden grep empty.
4. Full workspace/native package/Clippy/fmt; exact-head requiredCI, independent
   whole-card review, merge queue and verified terminal landing/main ancestry.

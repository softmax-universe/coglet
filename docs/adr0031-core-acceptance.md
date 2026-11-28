# ADR-0031 core acceptance ledger

Task `t_01a2104f04bd501f`; PR235 DRAFT / DO NOT MERGE OR DEPLOY.
Original acceptance unchanged. Incremental reviews are NOT whole-card approval.

Anchors: receiver/tail33d051f; conflict integration c27c1e6; router15f4d3a;
signed aliases e01c5cc9; grant/install d475461; CLI/mock051cd40;
raw Session d2762f8; store2c2e9ed; receiver `c09b5077fe909c6281e8ba4e27e2333394580e97`.
Logs relative to workspace (repo parent). Historical details remain in ledger
history and `crates/coglet-runtime/receiver-qualification.md`.

## Original requirement → actual evidence → gap

| Requirement | Source / named execution / result | Remaining gap |
|---|---|---|
| Signed patch target/base CAS/generation/paths/encoded cap | Primitive/store/transport manage_patch + patches_tests; receiver matrix | Shared language-neutral reference+mock conflict/replay/path/oversize conformance unqualified |
| Runtime manage/hash/manage_step | d475461 library158/native191 serial PASS, prior grant-runtime-lib.log/alias-grant-native-lib.log | Full runtime PACKAGE lifecycle44/fault1 conversion pending; library is not package green |
| Install original staging; installed WAL cuts/audit/receipts | 3990a1d/e7e16fe/d475461; manage_install_iroh default2/native2 PASS (alias-install-final-{default,native}.log). Encrypted gen5→real install→successor6→original receipt/reopen/start; original signed aliases; rewritten proof denied before WAL | Mixed legacy root+patch successor; preinstall revoke/cancel/expiry; generation across uninstall/key rotation. Handler reopen is NOT daemon death |
| Logs/tail across death | 33d051f production_daemon_patch_install_native_tail_sigkill_resume_and_later_wasm: actual WASI marker/exact hash/nonzero compute/stable cursor/later guest without another start | Original-ID QUEUED patch SIGKILL; changed-Wasm/tamper daemon cuts; product rotation. Bounded retained stream never drops history |
| Qualified H→signed patch→encrypted deploy | 15f4d3a+successors; both transform bins rebuilt; full hub134PASS/3ignored (consumer-hub-final2.log) | Initial deploy only; installed update fails closed. Synthetic envelope is NOT paired-architecture H qualification |
| Actual daemon restart | Prior native saga1PASS (alias-grant-daemon.log) | Earlier reviewer restart timeout→PASS UNKNOWN cause, no clock relaxation; not rerun for test-only successor |
| source_tree/audit | 15f4d3a build21, fd/no-follow source, audit rollback/capacity; hub above | Finite trusted-FS profile, not arbitrary toolchain/hostile-network-FS deadline |
| Promotion one store/stage gates | 15f4d3a admission20+installation4; hub green | Owner t_01a210d847e37090 retains stage3 prepare/dispatch/attestation; no new backend/activation |
| Aliases/grants/cutoff | d475461 delegation4+grant4; encrypted alias install2/original receipt/WAL; original signature before projection; *_at keys/no-clock canonical-only | Not full alias conformance; no authority/deadline extension/historical rewrite |
| CLI packages/enroll/push | 051cd40 CLI16PASS (consumer-final-packages.log): source_tree/current closed record/manage_step; real run/replay/current2.0 enroll. Operator push/deploy2 real encrypted retained | attach/manage client absent; common conformance unqualified. Unsigned local package provenance is operator assertion, not router attestation |
| Mock conversion | 051cd40 mock38PASS; real encrypted identity/consumption/revoke/disconnect negatives; old offer preserves invite; current bootstrap launcher PASS | Shared reference+mock patch/tail wire harness absent. MockHub's shared Kernel alone doesn't prove device receiver |
| Raw Session security | d2762f8 manage_session_boundaries3PASS: FIN/trailing/missingFIN/quarantine cleanup; held2 client+receiver slots/full2 reuse after deadline; no unary/source polling on typed denial | Raw callback returns unavailable, not invented applied/queued success; no durable execution admission. Retired fetch has no code-export equivalent |
| Store process death/races | 2c2e9ed manage_store_recovery5PASS/1ignored helper explicitly run at4 SIGKILL boundaries (store-recovery-final-focused.log): before INSERT, after INSERT before admission COMMIT, verifier before completion writes, after terminal COMMIT. Original SQL request/digest/signed bytes/scope/pins/receipt/audit, staged winner ID, same-ID retry/reopen; independent SQLite connections CAS/non-rewind; final verifier expiry rollback | SYNTHETIC executable verifier/data-only Wasm. NOT queued cogletd crash/native/wire proof. Races align starts, not forced SQL lock order. Old store/session tests retained until ordered Git deletion |
| Proto full inventory | cargo test --locked -j2 -p coglet-proto --no-fail-fast:135PASS/21FAIL/3ignored exit101,37 top-level summaries excluding nested child summaries (store-recovery-final-proto.log) | Red ONLY accepted_refs19/git_session_iroh2. New helper accounts for third ignored test but is explicitly executed4times. No old failing coverage deleted |
| Local proof callers | 051cd40 actual unsigned build→prepare5→native daemon5 committed/nonzero-compute→independent replay PASS (consumer-helper-smoke.log) | NOT hosted Unforged or fixture recapture; original fixtures unchanged |
| Delete Git/hub0 | Router builder/saga no Git wire; CLI no hub0 dependency; gate/trace/CLI/mock forbidden-pattern search empty this run | Original ALL-crates grep remains NONEMPTY. Replace historical/runtime consumers before deletion; preserve accepted Git-tree hashing |
| Locks | Prior full locked/offline PASS root,sim/native,visualizer/native,factory,Softmax HubTransport,iroh-driver,unforged driver (consumer-locks-final.log); prepare refreshed/locked built | Unforged bridge needs absent sibling checkout; repeat closures after dependency deletion. This increment adds no dependency |
| Current receiver wire subset | c09b5077 runner21PASS/0skip +147 evidence mutants (receiver-final.log); signed root patch/install, native stepzero/exact hash/compute, original-WAL oracles; input3/helper6 | Aliased frozen controls only; four retired fetch inputs explicitly archived. Shared new patch/tail/mock corpus absent; pause timeout→PASS cause UNKNOWN |
| Workspace/CI/review/landing | Current workspace all-target check/native runtime strict all-targetClippy/fmt/diff PASS (receiver-{workspace,clippy}-final.log) | Full workspace/native PACKAGE/Clippy/cross-arch/conformance/exact-head requiredCI/whole-card review/queue/main ancestry NOT complete |

## Review and failed evidence

Current scoped c09b5077 review sa-0-3761b627 APPROVED, independently helper6
and original evidence21/147mutants. NOT whole-card approval. Initial pause twice
timed out (receiver-first.log/receiver-current-all.log), later diagnostic/current
passes: cause UNKNOWN, no clock/deadline relaxation. Mid-edit checker run failed;
clean final runner/checker passes. Sweepabac0676 reports7 hosted failures on
bd6f579, not successor clearance; no cause/waiver/merge inferred.

## Ordered same-card continuation

1. Finish current consumer/shared wire harness and remaining equivalent old-store
   controls. Current CLI/grants/install/saturation/raw FIN/store crash primitives
   above are done; don't redo them. Native restart anomaly stays UNKNOWN.
2. Original-ID queued daemon crash, changed module/tamper, mixed histories,
   preinstall terminalization/generation persistence BEFORE Git deletion.
3. Delete obsolete Git/hub0, refresh all locks, original forbidden grep empty.
4. Full workspace/native package/Clippy/fmt; exact-head requiredCI, independent
   whole-card review, merge queue and verified terminal landing/main ancestry.

Next source: common current signed patch/tail black-box corpus and both real/mock
receiver routing; CLI attach, remaining accepted_refs/git_session equivalents and
runtime lifecycle controls remain gaps. Preserve frozen archived inputs. New21
receiver subset above is done; do not repeat setup conversion. Compilation,
synthetic architecture artifacts and queued receipts are not acceptance.

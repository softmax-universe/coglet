# ADR-0031 core acceptance ledger

Task `t_01a2104f04bd501f`; PR235 DRAFT / DO NOT MERGE OR DEPLOY.
Original acceptance unchanged. Incremental reviews are NOT whole-card approval.

Anchors: receiver/tail33d051f; conflict integration c27c1e6; router15f4d3a;
signed aliases e01c5cc9; grant/install d475461;
CLI/mock `051cd405b92846715fd57ae8f813d2900b6ce5ab`;
raw Session `d2762f833d55e4329c1ed7de00f148c4e916253c`.
Logs relative to workspace (repo parent). Older details:
`crates/coglet-runtime/receiver-qualification.md` and ledger history.

## Original requirement → actual evidence → gap

| Requirement | Source / named execution / result | Remaining gap |
|---|---|---|
| Signed patch target, base CAS, generation, paths, encoded cap | Patch primitive/store/transport increments; manage_patch + authority patches tests, receiver matrix | Shared language-neutral reference+mock conflict/replay/path/oversize conformance unqualified |
| Runtime manage controls/hash/manage_step | d475461 default library158/native library191 serial PASS, prior grant-runtime-lib.log/alias-grant-native-lib.log | Full runtime PACKAGE lifecycle44/fault1 legacy conversion still pending; library is not package green |
| Install original staged patch; installed cuts/audit/receipt/WAL | 3990a1d/e7e16fe/d475461; manage_install_iroh default2/native2 serial PASS (alias-install-final-{default,native}.log). Encrypted root gen5→real install→successor gen6→original receipt/reopen/start, original signed aliases; rewritten proof refused before private WAL | Mixed legacy root+patch successor; preinstall revoke/cancel/expiry; generation through uninstall/key rotation. Handler/WAL reopen is NOT daemon crash |
| Durable logs/tail across daemon death | 33d051f production_daemon_patch_install_native_tail_sigkill_resume_and_later_wasm; receiver matrix: real WASI marker, exact code hash, nonzero compute, stable cursor and later guest without another start | Original-ID QUEUED patch SIGKILL; changed-Wasm/tamper daemon cuts; product rotation. Bounded retained stream never drops history |
| Qualified H→signed patch→encrypted deploy | 15f4d3a + successors; BOTH transform bins explicitly rebuilt. Fresh cargo test --locked -j2 -p coglet-hub --no-fail-fast:134 PASS/3 ignored (consumer-hub-final2.log) | Initial deploy only; installed update fails closed. Synthetic CI envelope is NOT paired-architecture H qualification |
| Actual cogletd restart | Prior native saga1 PASS (alias-grant-daemon.log) | Earlier reviewer restart timeout→PASS UNKNOWN cause, no clock relaxation; not rerun for test-only successor |
| source_tree/audit | 15f4d3a build21, fd/no-follow source and audit rollback/capacity; fresh hub above | Finite trusted-FS profile; not arbitrary toolchain/hostile-network-FS deadline (prior ledger has bounds) |
| Promotion one store/stage gates | 15f4d3a admission20+installation4, fresh hub suite green | Existing owner t_01a210d847e37090 retains stage3 prepare/dispatch/attestation; no activation/new backend |
| Aliases/grants/cutoff | d475461 delegation4+grant4; encrypted alias install2/original receipt/WAL. Original signature before projection; *_at canonical keys, no-clock APIs canonical-only | Not full alias conformance; no authority/deadline extension or historical rewrite |
| Current CLI packages/enrollment, push and remote consumers | 051cd40 full CLI16 PASS (consumer-final-packages.log): source_tree/current closed build record/manage_step; real build/run/replay; current2.0 enroll/recover/consumed invite refusal. Current schema rejects historical/extra/array package record without rewriting. Operator push/deploy2 real encrypted tests retained | attach/manage client still absent; common conformance not qualified. Local unsigned provenance is an operator assertion, not qualified router source attestation |
| Mock conversion | 051cd40 full mock38 PASS, same package log;5 real encrypted hub tests retain identity/consumption/revoke/disconnect negatives; obsolete offer refuses without consuming invite. mock_hub_peer bootstrap uses2.0; actual launcher PASS (consumer-final-launcher.log) | Shared reference+mock patch/tail wire harness remains; MockHub's shared Kernel does not prove device receiver by itself |
| Proto equivalent security/recovery coverage | d2762f8 FULL cargo test --locked -j2 -p coglet-proto --no-fail-fast:130 PASS/21 FAIL/2 ignored exit101 (consumer-proto-final.log), excluding nested child summaries. saturation5 PASS; new manage_session_boundaries3 PASS: FIN/trailing/missingFIN/quarantine cleanup; held2 client+receiver slots and full2 reuse after deadline; no unary/source polling on typed denial | Red ONLY accepted_refs19 and git_session_iroh2. Original old tests remain until replacement/deletion. New raw patch fixture returns unavailable, not fabricated queued/applied success; no durable/executable admission. Retired fetch has no new code-export equivalent; production tail/revocation remains receiver scope |
| Local proof/fixture callers | 051cd40 hashes real precompiled inputs via shared oracle; unsigned build→prepare5→native daemon5 committed/nonzero-compute→independent replay PASS (consumer-helper-smoke.log) | NOT hosted Unforged or fixture recapture; existing fixtures unchanged |
| Delete Git control modules/deps/subprocesses/hub0 | Router builder/saga no Git wire; CLI no hub0 dependency. Historical artifacts/progress fail closed unchanged | Original forbidden grep remains NONEMPTY (consumer-forbidden-grep.log). Replace runtime/proto historical consumers before deletion; keep accepted Git-tree hashing |
| Lock closure | Full locked/offline metadata PASS root,sim/native,visualizer/native,factory,Softmax HubTransport,iroh-driver,unforged driver (consumer-locks-final.log); prepare refreshed then full locked/offline PASS (consumer-prepare-locked.json); actual prepare locked build PASS | Unforged bridge needs absent sibling checkout (prior gap); repeat closures after dependency deletion |
| Workspace/CI/review/landing | Current workspace all-target check, strict CLI/mock/proto all-target Clippy+mock test-controls/fmt/diff PASS (consumer-final-workspace.log/consumer-final-all-clippy.log) | Full workspace tests/native PACKAGE/Clippy/cross-arch/conformance/exact-head CI/whole-card review/queue/main ancestry NOT complete |

## Review and failed evidence custody

051cd40 static scoped review sa-0-f195de20 found no P1/P2; no independent test
claim. d20e9f3 raw test review found P2 single-replacement false positive (one of
two permits could leak). Fixed d2762f8 to hold BOTH replacements concurrently;
separate scoped review sa-0-dea81d9d approved exact d2762f8 and reran3 PASS.
Neither is whole-card approval. Retain initial CLI/package RED logs, raw test
compile/queued-success refusal diagnostics, and corrected current-wire runs.
consumer-hub-final.log failed4 R3 cases with Denied; rebuilding BOTH transform
bins then consumer-hub-final2.log passed. No source/clock weakening or CI waiver.
Sweeps report hosted failures on419e4e5/072b592/d475461, NOT successor clearance.

## Ordered same-card continuation

1. Finish current consumer/shared wire harness and equivalent old-store recovery
   coverage. CLI/grant/install/saturation/raw FIN primitives above are done;
   don't redo them. Native restart anomaly stays unknown, retain diagnostics.
2. Original-ID queued daemon crash, changed module/tamper, mixed history,
   preinstall terminalization and generation persistence BEFORE Git deletion.
3. Delete obsolete Git/hub0, refresh all locks, original forbidden grep empty.
4. Full workspace/native package/Clippy/fmt; exact-head required CI, independent
   whole-card review, merge queue and verified terminal landing/main ancestry.

No row closes from helper/static review, compilation, ignored selector, synthetic
architecture artifacts, queued receipt or queue entry alone. Only actual main
conflicts merged at c27c1e6; no force-push or historical custody rewrite.

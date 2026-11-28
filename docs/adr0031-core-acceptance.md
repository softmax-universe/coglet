# ADR-0031 core acceptance ledger

Task `t_01a2104f04bd501f`; PR235 DRAFT / DO NOT MERGE OR DEPLOY. Original
acceptance is unchanged; this ledger is NOT whole-card approval.

Sources: receiver/tail `33d051fb4d46bd915389485de0d79c166baff97d`; actual-conflict
integration `c27c1e6`; router `15f4d3a11bf99bcc3b51bd1f629384c41f9022f8`;
original-signed delegation `e01c5cc9dcd8bc6c863219298189e6040df9aede`.
Grant/install successor is the code commit containing this ledger (recorded in
card checkpoint). Logs are relative to task workspace, parent of `repo/`.
Earlier receiver evidence: `crates/coglet-runtime/receiver-qualification.md`.

## Requirement → executed evidence → remaining gap

| Original requirement | Source / named command or test / result | Remaining gap |
|---|---|---|
| Signed filesystem patches: target/router, base CAS, generation, paths, encoded cap | `3038d55` + receiver increments; manage_patch and authority patch tests (receiver matrix) | Shared language-neutral reference+mock conflict/replay/path/oversize conformance unqualified |
| Runtime manage controls, current hash, runtime.manage_step | Successor: `cargo test --locked -j2 -p coglet-runtime --lib`:158 PASS (`grant-runtime-lib.log`); serial native lib191 PASS (`alias-grant-native-lib.log`) | Full runtime PACKAGE still requires lifecycle/fault conversion; library green is not package green |
| Install consumes original staged patch; installed cut and original audit/receipt/WAL | `3990a1d`,`e7e16fe` + successor; `cargo test --locked -j2 -p coglet-runtime --test manage_install_iroh`:2 PASS; serial native-engine same target2 PASS (`alias-install-final-{default,native}.log`). Canonical and original-signed-alias paths each exercise encrypted root patch→real install→successor→original-WAL recover/start and receipt retry | Mixed legacy-root/patch-successor; preinstall revoke/cancel/expiry; generation after uninstall/key rotation. Native handler recovery is NOT daemon SIGKILL |
| Durable ordered logs and authorized tail across daemon death | `33d051f`; production_daemon_patch_install_native_tail_sigkill_resume_and_later_wasm (earlier native proof) | Original-ID QUEUED patch SIGKILL, changed-Wasm/tampered-artifact daemon proofs; product rotation unqualified. Bounded stream never drops history |
| Qualified H build→signed patch→encrypted deploy | `15f4d3a` + successor; both transform bins built; `cargo test --locked -j2 -p coglet-hub`:134 PASS/3 ignored (`alias-grant-final-hub.log`), includes build21/saga2/admission20/installation4 | Initial deploy only, absent base; installed router update fails closed. Synthetic CI envelope is NOT production paired-architecture H qualification |
| Actual cogletd deploy/restart | Successor native cogletd built explicitly; `COGLET_TEST_COGLETD=<absolute native binary> cargo test --locked -j2 -p coglet-hub --test operator_saga operator_cogletd_deploy_running_stop_status -- --ignored --exact`:1 PASS (`alias-grant-daemon.log`) | Earlier reviewer restart timeout at operator_saga:679 then PASS remains UNKNOWN CAUSE. Diagnostics include child status/stderr; no timeout increased. Pass does not erase anomaly |
| source_tree provenance and immutable signing/audit | `15f4d3a`; current provenance2.0/build21, fd-relative no-follow/nonblocking source tests, metadata/audit rollback/capacity tests; earlier transform admission7 PASS | Finite trusted-filesystem profile1024 entries/256 files/64KiB each/1MiB total/depth8/10s, metadata1MiB. Not arbitrary toolchain or hostile-network-FS hard deadline proof |
| Promotion consumers, one store/stage2/stage3 gates | `15f4d3a`; admission20+installation4 green in successor hub suite | Producer owner t_01a210d847e37090 retains stage3 preparation/dispatch/attestation; no activation/new backend claim |
| Signed aliases and provisioned grants, exclusive cutoff | Successor manage_grant_aliases4 + manage_delegation_aliases4 PASS (`alias-grant-final-focused.log`): canonical SQL invite/scope/update/tombstone keys, no-clock/cutoff, duplicate collisions, wrong generation/method/ticket, ended ticket/reopen; original signature before install validation-only projection, closed envelope/target/rewritten-signature negatives; held boundary rejects alias after cutoff. Actual encrypted install2 above retains ORIGINAL proof and original intent; direct receiver rejects rewritten proof without WAL | Not full alias conformance. Convenience provisioning without time accepts only canonical names; explicit *_at APIs accept aliases with trusted sample. Existing historical SQL rows/journals/receipts never rewritten. No new authority |
| Proto integration conversion without lost negatives | Successor FULL `cargo test --locked -j2 -p coglet-proto --no-fail-fast`:122 PASS/27 FAIL/2 ignored, exit101 (`alias-grant-final-proto.log`); totals exclude nested child summary. Current signing/transport/enrollment/delegation tests pass | Red targets ONLY accepted_refs, git_session_iroh, saturation_iroh. Equivalent current manage recovery/security tests still required; old Git provisioning now refuses under current schema, not restored for tests |
| CLI push/attach, mock, gate, trace, status | `15f4d3a` operator source_tree push/deploy; earlier CLI operator2/schema49valid+157invalid PASS | Offline CLI provenance still legacy; attach/mock/gate/trace/common conformance remain |
| Delete Git control paths/deps/subprocesses and hub0/dual types | Router builder/saga no Git subprocess/wire; retained original artifacts/progress fail closed unchanged | Original forbidden grep NOT empty. Runtime/proto/mock/CLI/historical recovery consumers need replacement. Keep accepted filesystem Git-tree hashing |
| Lock closure | `c27c1e6`; full locked/offline metadata passed root,sim/native,visualizer/native,factory,Softmax HubTransport,iroh-driver,unforged driver | New-main unforged bridge/prepare need sibling Unforged; missing checkout not pass. Repeat affected closures after dependency deletion |
| Whole build/CI/review/queue landing | Successor workspace all-target check, strict proto+hub all-target Clippy and native-runtime all-target Clippy, fmt/diff PASS (`alias-grant-workspace-check.log`,`alias-grant-final-clippy2.log`,`alias-grant-native-clippy2.log`) | Full workspace test, serial full native PACKAGE, shared conformance, exact-head required CI, independent whole-card review and merge queue/main ancestry NOT complete |

## Custody, review and anomalous evidence

Only actual main conflicts (two consumer locks) merged at c27c1e6; no catch-up
force push, historical WAL/signature rewriting or acceptance exceptions.
Prior scoped reviews sa-0-6bd777c7 (15f4d3a) and sa-0-304cbfd1 (072b5928) are NOT
whole-card approval. Earlier redundant clock sampling hung build races (trusted
callback reentered Authority mutex); fixed without removing held-boundary cutoff.
Retain failed alias-hub.log and grant/install RED logs; fixture ticket/closure
compile errors were fixed before green, not hidden passes.

Sweep0f146883 reported ten hosted failures on419e4e5; sweep3e0bf2aa reported eight
on072b592. No cause or successor-head waiver inferred. Draft remains incomplete.

## Ordered same-card continuation

1. Remaining mock/CLI/gate/trace/status and three legacy proto targets, equivalent
   security/recovery coverage, BOTH shared reference+mock suites. Grant and embedded
   install alias primitives now implemented; do not redo them. Native restart cause
   stays unknown; preserve diagnostics if reproduced, never guess a timeout fix.
2. Queued-original-ID daemon crash, changed module/tamper, mixed history,
   preinstall terminalization and generation persistence before Git deletion.
3. Delete obsolete Git/hub0 paths, refresh locks, original forbidden grep empty.
4. Full workspace/native package/Clippy/fmt, exact-head required CI, independent
   whole-card review, required merge queue and terminal landing/main ancestry.

No row closes from helper review, compilation, ignored selector, synthetic paired
architecture artifact, queued receipt or queue entry alone.

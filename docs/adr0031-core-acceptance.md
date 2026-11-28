# ADR-0031 core acceptance ledger

Task `t_01a2104f04bd501f`; PR #235 is DRAFT / DO NOT MERGE. Original acceptance
is unchanged. This is an incremental ledger, NOT whole-card approval.

Source: receiver/tail `33d051fb4d46bd915389485de0d79c166baff97d`; real-conflict
integration `c27c1e6`; qualified router `15f4d3a11bf99bcc3b51bd1f629384c41f9022f8`;
current-delegation increment `e01c5cc9dcd8bc6c863219298189e6040df9aede`.
Evidence logs below live in the task workspace (parent of `repo/`). Earlier
receiver tests are indexed in `crates/coglet-runtime/receiver-qualification.md`.

## Requirement → executed evidence → remaining gap

| Original requirement | Exact source / named command or test / result | Remaining gap |
|---|---|---|
| Signed plain-filesystem patches: target/router, base CAS, generation, paths, encoded cap | `3038d55` + receiver increments; `manage_patch` and authority patch tests (receiver matrix) | Shared language-neutral reference+mock conflict/replay/path/oversize conformance unqualified |
| Runtime manage controls, current hash, runtime.manage_step | `e01c5cc9`; `cargo test --locked -j2 -p coglet-runtime --lib`:158 PASS (`alias-runtime-lib.log`); `RUST_TEST_THREADS=1 cargo test --locked -j2 -p coglet-runtime --features native-engine --lib`:191 PASS (`alias-native-lib.log`) | Full runtime PACKAGE still requires lifecycle/fault conversion; library green is not package green |
| Initial install consumes original staged patch; installed cut, audit/receipt/WAL | `3990a1d`, `e7e16fe`; `production_patch_install_status_successor_reopen_and_start`, signed changed-Wasm native test, SQL-failure/revocation recovery (receiver matrix) | Mixed legacy-root/patch-successor recovery; preinstall revoke/cancel/expiry; generation after uninstall/key rotation |
| Durable ordered logs and authorized tail across daemon death | `33d051f`; `production_daemon_patch_install_native_tail_sigkill_resume_and_later_wasm` (earlier native proof) | Original-ID QUEUED patch SIGKILL recovery, changed-Wasm/tampered-artifact daemon proofs; product rotation unqualified. Bounded stream never drops history |
| Qualified H build → signed current patch → encrypted deploy | `15f4d3a`; both transform bins built; `cargo test --locked -j2 -p coglet-hub`:134 PASS/3 ignored, rerun on `e01c5cc9` (`alias-hub2.log`) includes build21, saga2, promotion admission20+installation4 | Initial-deploy-only profile, absent base; installed router update fails closed. Test synthetic CI envelope is NOT production paired-architecture H qualification |
| Actual cogletd deploy and restart | Native cogletd built explicitly; `COGLET_TEST_COGLETD=<absolute native binary> cargo test --locked -j2 -p coglet-hub --test operator_saga operator_cogletd_deploy_running_stop_status -- --ignored --exact`:1 PASS on `e01c5cc9` (`alias-final-daemon.log`); prior unchanged-body diagnostics11 sequential PASS (`restart-diagnostic-{1..11}.log`) | Prior independent reviewer restart timeout at operator_saga:679 then PASS remains UNKNOWN CAUSE. New timeout includes child exit/stderr; no timeout increased. Repeated passes do not erase anomaly |
| source_tree provenance, immutable signing/audit | `15f4d3a`; current provenance2.0/build21; source fd-relative/no-follow/nonblocking tests; metadata+audit rollback/capacity tests; transform admission7 earlier PASS | Finite trusted-filesystem profile:1024 entries/256 files/64KiB each/1MiB total/depth8/10s; metadata capped1MiB. Not arbitrary toolchain/hostile network FS hard deadline proof |
| Promotion consumers, one store and stage2/stage3 gates | `15f4d3a`; admission20+installation4 PASS in `alias-hub2.log` | Producer owner `t_01a210d847e37090` retains stage3 preparation/dispatch/attestation; no new backend/store or activation claim |
| Signed delegation aliases: verify ORIGINAL bytes, exact exclusive cutoff | `e01c5cc9`; `manage_delegation_aliases`3 PASS: mixed aliases, wrong method, cutoff/no-clock, held-boundary recheck, raw SQL/reopen, rewritten-signature attack, removed Git denial. Real encrypted seeded-install `production_manage_alias_original_delegation_canonical_receipt_and_wal_reopen` PASS (default/native lib) | Provisioned-grant canonicalization and aliases inside hub.install wire schema remain. New helper projection is never persisted; immutable proof is retained. Not full alias conformance |
| Proto integration conversion without lost negatives | `e01c5cc9`; enrollment_iroh1/delegation_iroh1/transport2/signing2/manage_delegation_aliases3 PASS (`alias-converted-green.log`); current golden delegation and historical ref signature/domain negatives retained | Fresh FULL proto inventory:117 PASS/27 FAIL/2 ignored (`alias-final-proto-inventory.log`, exit101). Failing targets ONLY accepted_refs, git_session_iroh, saturation_iroh; equivalent manage/recovery/security conversion still required |
| CLI push/attach, mock, gate, trace, status | `15f4d3a` operator push/deploy source_tree; prior CLI operator2 and schema49valid/157invalid PASS | Offline CLI provenance still legacy; attach/mock/gate/trace, grants, common conformance remain |
| Delete Git control plane/deps/subprocesses, hub0/dual types | Router builder/saga no longer shells out to Git or uses Git wire; original retained artifacts/progress fail closed unchanged | Original forbidden grep NOT empty. Runtime/proto/mock/CLI and historical recovery consumers still require replacement; no exception. Keep accepted filesystem Git-tree hashing |
| Lock closure | `c27c1e6`; full locked/offline metadata passed root,sim/native,visualizer/native,factory,Softmax HubTransport,iroh-driver,unforged driver | New-main unforged bridge/prepare require sibling Unforged; bridge missing checkout not a pass. Repeat all affected closures after dependency deletion |
| Whole build/CI/review/queue landing | `e01c5cc9`; workspace all-target check, strict all-target proto+hub Clippy and native runtime Clippy PASS (`alias-workspace-check.log`,`alias-final-clippy.log`,`alias-native-clippy.log`); fmt/diff PASS | Full workspace test, full serial native PACKAGE, conformance, final hosted checks, independent whole-card exact-head review and merge queue/main ancestry NOT complete |

## Integration / review / anomalous evidence

Only actual main conflicts (two consumer locks) were merged at `c27c1e6`; no
force push/catch-up or historical WAL rewriting. Prior independent scoped review
`sa-0-6bd777c7` approved `15f4d3a`, NOT whole-card acceptance. Current scoped review
initially found a compile defect; fixed before qualification. An added redundant
clock sample also hung two build race tests (trusted callback reentered Authority
under its mutex); removed the extra sample, retaining original sampling contract
and explicit held-boundary cutoff recheck. Full hub then134 PASS. Failed runs
`alias-hub.log` and `alias-red*.log` remain evidence, not hidden clean reruns.

Operator sweep0f146883 reported ten terminal hosted failures on predecessor
`419e4e5bfc44fb3ad0e07597117e1f7bb57246c4`. No cause or successor-head waiver
inferred. New source does not claim full CI green or clean daemon qualification.

## Ordered same-card continuation

1. Complete grant and install-wire aliases, remaining mock/CLI/gate/trace/status
   and three legacy proto targets; keep original equivalent security/recovery
   coverage and run BOTH shared reference+mock suites. Diagnose native restart
   anomaly if reproduced; retain child stderr/status rather than guessing.
2. Close queued-original-ID daemon crash, changed module/tamper, mixed history,
   preinstall terminalization and generation persistence before Git deletion.
3. Delete obsolete Git/hub0 paths and refresh locks; original forbidden grep empty.
4. Full workspace/native package/Clippy/fmt, exact-head required CI and genuine
   independent whole-card review, then required merge queue and terminal landing.

No row closes from a helper review, compilation, ignored selector, synthetic
paired-architecture artifact, queued receipt or queue admission alone.

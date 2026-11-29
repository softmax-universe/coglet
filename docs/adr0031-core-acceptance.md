# ADR-0031 core acceptance ledger

Task `t_01a2104f04bd501f`; PR235 DRAFT / DO NOT MERGE OR DEPLOY.
Original acceptance unchanged; scoped approval is NOT whole-card approval.

Phase **B2 CLOSED; B3a CLI half done (local-2 schema+client); B3b1 router local-2 parse DONE (hub operator_attach_closed_envelope_and_bounds PASS, clippy clean); B3b2a private-result store DONE (operator_attach_private 2PASS: reserve/commit/fail/purge/quota; clippy+fmt clean); B3b2b admission mapping+dispatch+recheck+deadline NEXT**. B1 source `c3303e44`; B2 mapping `docs/evidence/adr0031-b2/mapping.md` (device_lifecycle 43PASS/0FAIL; proto accepted_refs+git_session archived).
B2 done: 2runtime fetch+accepted_refs19/git_session2 mapped+removed. Next B3
attach (ADR247 MERGED64804bba,main ancestry verified), B4 full inventories.
Evidence: `docs/evidence/adr0031-b1-c330.md` + raw logs alongside.
Historical rows below are retained results, NOT fresh executions.

## Original requirement → named evidence → remaining gap

| Requirement | Named source/command/count/exit/evidence | Remaining gap |
|---|---|---|
| Common CAS/replay/path/cap/install/tail | 2b67606 `manage-preinstall-conformance.py --installed --tail`:50 EACH reference+mock,0skip,exit0 (18+21+11),OpenSSL/rawiroh,original receipt/tree/gen reopen; MANAGE_TAIL_QUALIFICATION.md | Not native/daemon/fullrouter |
| Mock log producer | 2b67606 log_tests4/fullmock48 PASS; atomic SQL files/chunks/highwater/quota,Unicode/split32768/pressure/fault/reopen | Stopped,not guest/rotation |
| Shared tail | Same11:bytes/cursors/credit/cap/highwater/starvation/reopen/grants; MANAGE_TAIL_QUALIFICATION.md | Synthetic Engine→real run_next;not native/rotation |
| Encoded-size refusal | b09f201 manage_session_boundaries4PASS:cap+1/u64max typed,no handler/quarantine,malformed reset,exactcapcredit | No actual64MiB upload |
| Runtime manage/hash/manage_step | d475461 lib158/native191 serialPASS | Full PACKAGE red; lib != package |
| Install/code cuts | e2cd614 manage_install_iroh2PASS; earlier native2 actual guest/running handler/WAL reopen+aliases | Mixed roots,preinstall terminalization,generation uninstall/rotation;handler != daemon |
| Native reply schema | 947ed9e policy_local::reply_tests6PASS; disjoint patch/historical shape,pin64/40,original vectors+both validators; policy-schema-unit-final.log | Shape/consistency != signature authentication |
| Receipt migration | aa3c2a0+d78 `hub_receipt_{original_push_retry_retains_single_boundary,pending_recovery_selects_current_original_intent,queued_never_applied_without_boundary,survives_restart}`4PASS EACH default/native; MANAGE_MIGRATION.md | Handler/WAL,not installed daemon death |
| Queued root authority/supersession/pagination | 1d46e1b `hub_receipt_preinstall_`3 EACH; installed_push_drains_more_than_one_recovery_batch1 EACH; docs/evidence/adr0031-queued-recovery-1d46.md | Recovery not concurrent verifier revoke;130 backlog rows explicitly test-local |
| Installed pre-effect recovery | b5e8eca `installed_push_original_id_queued_then_applied`, installed_push_cases::installed_push_stale_authority_fails_closed: part of focused3 EACH default/native,0fail/skip,exit0; current portable evidence. Actual encrypted admission,committed SQL queued,callback panic,NO WAL receipt/cut; retire poisoned owner,fresh recovery applied/failed OWN original,fenceclear,immutable pins/bytes/audit | Handler panic/reopen,NOT wireQUEUED/daemon death;fence field not running-step blocking proof |
| Installed vs refused artifact | b5e8eca start_and_restart_revalidate_installed_artifact_not_newer_staged_ref: focused3 EACH; invalid Wasm OWN failed/invalid_argument,original signed root/start+native recovery intact,failed delta not root staging,no cut; MANAGE_MIGRATION.md | Not changed-Wasm daemon proof |
| Real native rollback/restart | 947ed9e attestation_matches_applied_generation_after_restart native1PASS; A→B→A gen3,guest/receipts/SIGKILL; policy-schema-native-final.log | No changed-Wasm;producer inventory interrupted |
| Artifact tamper/loss | f920a68 start_refuses2 EACH default/native; original-WAL signature/loss,valid checksum+unmodified native control,refusal leaves WAL unchanged | Explicit start != recover_running/daemon tamper |
| Mock custody | e2cd6142PASS post-state/SQL-mirror fault+revocation/reopen,scoped/bidirectional method-ID collisions | Not autonomous mock/daemon |
| Lifecycle ledger fence | e2cd614 filesystem_only_boundary_collision_fences_present_ledgers_and_storage_errors1PASS,protolib29 | Absent retired ledger optional,malformed present refused;safe deletion pending |
| Daemon original queued death | c3303e44 installed_push_crash_reconciles_exactly_once + root hub_receipt_cogletd_sigkill_recovers_original_scope_and_no_duplicate_install:2PASS EACH default/native,0fail/skip,exit0,74.39/69.42s;docs/evidence/adr0031-b1-c330.md+rawlogs. Real wireQUEUED/pre-effectSQLfault/SIGKILL/originalWALnocut/authreconnect/autonomoussameID/onecut/exacttreegen/immutableintent | No changed-Wasm/tamper;handler mirror separate |
| Native tail/death | 33d051f production_daemon_patch_install_native_tail_sigkill_resume_and_later_wasm:realWASI/hash/compute/cursor/later guest without start | ChangedWasm/tamper/rotation |
| H→signed patch→encrypted deploy | 15f4d3a+e2cd614 both transformbins/fullhub134PASS3ignored,saga/promotion | Initial deploy only;installedupdate refused;crossarch E.180s interrupted→600sPASS != stability |
| source_tree/audit/promotion | build21+admission20+installation4PASS:fd/nofollow/auditrollback/capacity | Finite trustedFS;existing promotion owner retains stage3/one store |
| Alias/grants/cutoff | d475461 delegation4+grant4 original signedbytes before projection/exclusivecutoff/noclock; e2cd614 aliasinstall2;f920a68 direct forgeddelegation+validcontrol EACH | Full common aliases;no historical rewrite |
| CLI packages/enroll/push | 051cd40 CLI16;realrun/replay2.0/encrypteddeploy2;unsignedbuild→prepare5→native5→independentreplayPASS | B3attach OPEN;ADR247 merged64804bba;local provenance != qualifiedH |
| Store death/races | 2c2e9ed manage_store_recovery5PASS+1ignored helper explicitly4SIGKILLcuts;originalscope/audit/receipt/winner | Synthetic verifier/data-onlyWasm,not cogletd;alignedstart != forcedlocking |
| FULL inventory | Retained b5e8 default device_lifecycle45:42PASS3FAIL0ignored/filtered,167.59s,exit101;installed-custody-b5e8.md. Older f920 defaultpackages519/37/6;02b nativePACKAGEwatchdog124/incomplete333/19/2,attachment220 | c330 B1 focused fixed daemon;2fetch stillOPEN;no new fullinventory |
| Frozen receiver subset | c09b5077 runner21PASS0skip+147mutants;native stepzero/hash/compute/originalWAL,input3/helper6 | Four retired fetch inputs archived;older pause/restart UNKNOWN |
| Git/hub0 deletion | Earlier router/CLI/gate/trace/mock subset empty | D original ALL-crates grep NONEMPTY;preserve historical bytes/custody+FS Git-tree hash |
| Locks | 2b67606 eight full locked/offline closuresPASS incl factory/HubTransport | Real Unforged sibling absent;never fabricate;repeat after D |
| Integration/review/landing | c330 runtime strict alltargetClippy default/native+fmt/diffPASS;sa-0-3887ed11 exactsource scoped APPROVE;B1rawlogs | E workspace/nativePACKAGE/Clippy/crossarch/exactFINALCI/wholecardreview/queue/mainancestry OPEN |

## Retained failures and ordering

Focused baseline3FAIL (removed verifier waits2+old installconflict1). Attempted
clock None produced failed WAL receipts (not recoverable queued effect); replaced
with explicit postadmission callback panic. Initial repeated --exact refused by
libtest before tests; final commands use three OR filters, one --.
Sweep eb0e28 exactc64 apple-check/startup-budget red acknowledged,NOT cleared.
Prior apple-check merged duplicate sha2 remains actual integration issue.
ADR247 merged64804bba verified on main;no dependent attach implementation yet.
A finite common profile complete;B1 daemon installed/preinstall closed c330.
B2 obsolete-consumer mapping NEXT;B3attach;B4fullinventories. C changedWasm/
tamper/mixedroots/terminalization/generation. D Git/grep/locks. E finalgates.
Sole writer; no budget reset,scope waiver,new owners,merge or deployment.

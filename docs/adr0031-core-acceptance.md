# ADR-0031 core acceptance ledger

Task `t_01a2104f04bd501f`; PR235 DRAFT / DO NOT MERGE OR DEPLOY.
Original acceptance unchanged; scoped approval is NOT whole-card approval.

Phase **E final qualification NEXT; acceptance OPEN**.
864e48d fixes M1 obsolete offer: localRED;run.sh4M1+1nativePASS;
strictM1Clippy/fmt/diffPASS;sa-0-689e546c scopedAPPROVE,NOTwholecard.
e0ad qualifier exited101 consumers:2CLI failures;explicit nativecogletd
build fixes prerequisite;fullconsumers222PASS/4ignored,exit0.
ci-e0ad.md+hashedraw retain defaults/proto/common50EACH and all failures.
C2qualified49d8/Dqualified67df retained;exacte0ad AppleSUCCESS,
rust-coreFAIL M1;need NEWheadpair/workspace/native/CI/review/queue.

## Original requirement → named evidence → remaining gap

| Requirement | Named source/command/count/exit/evidence | Remaining gap |
|---|---|---|
| Common CAS/replay/path/cap/install/tail | 2b67606 `manage-preinstall-conformance.py --installed --tail`:50 EACH reference+mock,0skip,exit0 (18+21+11),OpenSSL/rawiroh,original receipt/tree/gen reopen; MANAGE_TAIL_QUALIFICATION.md | Not native/daemon/fullrouter |
| Mock log producer | 2b67606 log_tests4/fullmock48 PASS; atomic SQL files/chunks/highwater/quota,Unicode/split32768/pressure/fault/reopen | Stopped,not guest/rotation |
| Shared tail | Same11:bytes/cursors/credit/cap/highwater/starvation/reopen/grants; MANAGE_TAIL_QUALIFICATION.md | Synthetic Engine→real run_next;not native/rotation |
| Encoded-size refusal | b09f201 manage_session_boundaries4PASS:cap+1/u64max typed,no handler/quarantine,malformed reset,exactcapcredit | No actual64MiB upload |
| Runtime manage/hash/manage_step | d475461 lib158/native191;complete native c141553/0/4ignored exit0 | Finalhead E rerun |
| Install/code cuts | e2cd614 install2PASS;49d8 C2schema/lost-floor3+wireLifetime1 EACHmode;owner ruling;adr0031-c2-custody.md | Unsupported uninstall/keyrotation NOT PASS;C1/mixed qualified;final E |
| Native reply schema | 947ed9e policy_local::reply_tests6PASS; disjoint patch/historical shape,pin64/40,original vectors+both validators; policy-schema-unit-final.log | Shape/consistency != signature authentication |
| Receipt migration | aa3c2a0+d78 `hub_receipt_{original_push_retry_retains_single_boundary,pending_recovery_selects_current_original_intent,queued_never_applied_without_boundary,survives_restart}`4PASS EACH default/native; MANAGE_MIGRATION.md | Handler/WAL,not installed daemon death |
| Queued root authority/supersession/pagination | ff403d5 preinstall3EACH;expiry/revoke/stalepins immutablefailed/audit,noeffects;proto140/0/1ignored,libs165/198PASS;adr0031-c-terminal.md;1d46pagination retained | C1cancel3a5518PASS;handler/originalSQL,not daemon;130backlog test-local |
| Installed pre-effect recovery | b5e8eca `installed_push_original_id_queued_then_applied`, installed_push_cases::installed_push_stale_authority_fails_closed: part of focused3 EACH default/native,0fail/skip,exit0; current portable evidence. Actual encrypted admission,committed SQL queued,callback panic,NO WAL receipt/cut; retire poisoned owner,fresh recovery applied/failed OWN original,fenceclear,immutable pins/bytes/audit | Handler panic/reopen,NOT wireQUEUED/daemon death;fence field not running-step blocking proof |
| Installed vs refused artifact | b5e8eca start_and_restart_revalidate_installed_artifact_not_newer_staged_ref: focused3 EACH; invalid Wasm OWN failed/invalid_argument,original signed root/start+native recovery intact,failed delta not root staging,no cut; MANAGE_MIGRATION.md | Not changed-Wasm daemon proof |
| Real native rollback/restart | 528b689 manage_tail_daemon2PASS/69.74s;changedWasm/signedgen6/SIGKILL/nosecondstart/newcodehash+compute+marker/originaljournal+receipts+cursor;scopedAPPROVE;adr0031-c-528b689.md | Mixedroot3f38auth4EACH+WALreopen PASS;not daemon/native execution;adr0031-c-mixed.md |
| Artifact tamper/loss | 56c8ca7 native restart_revalidation_refuses_tampered_artifact1PASS/SIGKILL/originalWAL/freshchecksum/specificstartuprefusal/nosocket/unchangedrecords+WAL;normalresume1PASS;priorf920start2EACH | Mixedroots3f38auth/refusal/WAL PASS;changedWasm528b689 above |
| Mock custody | e2cd6142PASS post-state/SQL-mirror fault+revocation/reopen,scoped/bidirectional method-ID collisions | Not autonomous mock/daemon |
| Lifecycle ledger fence | e2cd614 collision guard;D2readonly8094;D3b2private84exact;434fretention10PASS | History bytes retained;E OPEN |
| Daemon original queued death | c3303e44 installed_push_crash_reconciles_exactly_once + root hub_receipt_cogletd_sigkill_recovers_original_scope_and_no_duplicate_install:2PASS EACH default/native,0fail/skip,exit0,74.39/69.42s;[B1 evidence and raw logs](https://github.com/softmax-universe/coglet/tree/f91bf295ada3e4b2dcb470e4bbfc6e5c36c16ec6/docs/evidence). Real wireQUEUED/pre-effectSQLfault/SIGKILL/originalWALnocut/authreconnect/autonomoussameID/onecut/exacttreegen/immutableintent | No changed-Wasm/tamper;handler mirror separate |
| Native tail/death | 33d051f production_daemon_patch_install_native_tail_sigkill_resume_and_later_wasm:realWASI/hash/compute/cursor/later guest without start | Rotation not qualified;changedWasm/tamper above |
| H→signed patch→encrypted deploy | 15f4d3a+e2cd614 both transformbins/fullhub134PASS3ignored,saga/promotion | Initial deploy only;installedupdate refused;crossarch E.180s interrupted→600sPASS != stability |
| source_tree/audit/promotion | build21+admission20+installation4PASS:fd/nofollow/auditrollback/capacity | Finite trustedFS;existing promotion owner retains stage3/one store |
| Alias/grants/cutoff | d475461 delegation4+grant4 original signedbytes before projection/exclusivecutoff/noclock; e2cd614 aliasinstall2;f920a68 direct forgeddelegation+validcontrol EACH | Full common aliases;no historical rewrite |
| CLI packages/enroll/push/attach | 03a25d6 fullCLI+hub185/0/3ignored47summaries;actualcogletd SIGKILL/authreconnect/originalread+tail/cursor/exactWALunchanged/noimplicitstep;admissionretire+precreditcancel/twopermitbarrier;suffixonlyafterexplicitstep;scopedAPPROVE;attach-03a25d6.md | Not whole-card;local provenance != qualifiedH |
| Store death/races | 2c2e9ed manage_store_recovery5PASS+1ignored helper explicitly4SIGKILLcuts;originalscope/audit/receipt/winner | Synthetic verifier/data-onlyWasm,not cogletd;alignedstart != forcedlocking |
| FULL inventory | c141native553/0/4ignored46outer+3selectedchildren1PASS/39filtered,exit0;adr0031-b4-c141b1d/.03a25proto138/0/1ignored;default399/0/3ignored;CLIhub185/0/3ignored;common50EACH,exit0 | B4closed;E exactfinal gates OPEN |
| Frozen receiver subset | c09b5077 runner21PASS0skip+147mutants;native stepzero/hash/compute/originalWAL,input3/helper6 | Four retired fetch inputs archived;older pause/restart UNKNOWN |
| Git/hub0 deletion | 434fgrepEMPTY;504FSretired;1dbtar;67dfmetadata14/bundle25 PASS, no fsck/looseRepo/Git launch;d5c2b2 report | Historical bundles/killable verifier+FS hash retained;E final rerun |
| Locks | 67df six full locked/offline closuresPASS/20trackedlocks;actual provisioned Unforged;d5c2b2 closures.json | Finalhead E |
| Integration/review/landing | c330 runtime strict alltargetClippy default/native+fmt/diffPASS;sa-0-3887ed11 exactsource scoped APPROVE;B1rawlogs | E workspace/nativePACKAGE/Clippy/crossarch/exactFINALCI/wholecardreview/queue/mainancestry OPEN |

## Retained failures and ordering

Retained failures: b5e8 clockNone terminalized (not queued); explicit callback
panic qualified handler only. B2 mapped+removed retired fetch/proto consumers.
Initial47259 localhub5FAIL before BOTH transformbins rebuilt; final full143/0/3.
No hosted clearance;3c576CI logs retained b4-56c8ca7/:Python+featurebuild
reproduced/repaired locally;Mac nativeenroll cancel unresolved.40653/bda41 retained.
B3tail STOP typedrefusal repaired;B4native/common PASS;ff403terminal PASS;
C1PASS;C2samepair qualified49d8;Dqualified;enroll/Apple UNKNOWN;Eopen.
Sole writer; no budget reset,scope waiver,new owners,merge or deployment.

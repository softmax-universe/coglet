# ADR-0031 core acceptance ledger

Task `t_01a2104f04bd501f`; PR235 DRAFT / DO NOT MERGE OR DEPLOY.
Original acceptance unchanged. Incremental reviews are NOT whole-card approval.

Current phase **A (incomplete)**. NEXT: actual mock committed log producer/tail
and the same neutral reference+mock cursor/reopen corpus. Do not redo installed
CAS/preinstall cases, skip to consumer deletion or wait on draft CI.
Code anchor `e2cd6149a8fd7fbbde09611648494ab0c7f5ea2c` (stopped mock install/CAS).
Logs below are in workspace (repo parent); older details in ledger history and
crate qualification docs. All historical anchors remain in those documents.

## Original requirement → evidence → remaining gap

| Requirement | Source / named execution / result | Remaining gap |
|---|---|---|
| Signed patch CAS/generation/paths/cap + common peers | e2cd614 common neutral Python/OpenSSL/raw-iroh `manage-preinstall-conformance.py --installed`: **39 EACH reference+mock/0skip**, exit0; manage-installed-final.{log,json}, manage-installed-inventory.json. Preinstall18 + stopped install/installed21: missing/stale base, replay, path/revision/executable/forgery/raw cap, one-file delta CAS, exact original preinstall/installed/install receipts + live tree/watermark after original-store reopen | Common log/tail absent; no native guest, mutable private-data or process-death claim |
| Raw receiver encoded-size refusal | b09f201 raw_patch_oversize_is_typed_before_handler_and_other_bad_fields_still_reset; manage_session_boundaries4PASS (manage-common-transport.log). Cap+1/u64max typed, malformed others reset, no handler/quarantine, exactcapcredit | No actual64MiB upload. Raw installed and preinstall refusals now common above |
| Runtime manage/hash/manage_step | d475461 lib158/native191 serialPASS, grant-runtime-lib.log/alias-grant-native-lib.log | PhaseB full runtime PACKAGE lifecycle44/fault1 conversion; library != package green |
| Install original staging / installed cuts | e2cd614 common actual signed install/status/installed delta; manage_install_iroh2PASS exit0 this run. Earlier3990a1d/e7e16fe/d475461 native2PASS (alias-install-final-native.log): actual guest/reopen/start/original aliases | PhaseC mixed historical root/current successor, preinstall terminalization, generation across uninstall/key rotation; no daemon death from handler reopen |
| Mock installed custody | e2cd614 own SQLite stopped-state/files/generation/receipts, Authority writer→state writer, no DeviceHandler delegation. `installed::mock_installed_state_first_receipt_recovers_failed_sql_mirror_after_revocation` + `mock_install_receipt_scope_and_cross_method_ids_are_fenced`:2PASS; fullmock44PASS/0ignored exit0 in manage-installed-final.log | Mock has no scheduler/guest/private-data mutation/log/tail; local mirror-fault/reopen not SIGKILL/autonomous retry. PhaseA tail next |
| Filesystem-only lifecycle fence | e2cd614 filesystem_only_boundary_collision_fences_present_ledgers_and_storage_errors:1PASS, fullprotolib29PASS exit0. Absent retired ledger no longer breaks install; present bad schema fails closed; both collisions retained | No full package green inference; remove obsolete ledger only phaseD |
| Logs/tail across death | 33d051f production_daemon_patch_install_native_tail_sigkill_resume_and_later_wasm: actual WASI marker/hash/nonzero compute/stable cursor/later guest without another start | PhaseA common tail/mock producer; phaseC original-ID QUEUED SIGKILL and changedWasm/tamper. Bounded retained stream != product rotation |
| Qualified H→signed patch→encrypted deploy | 15f4d3a+successors; e2cd614 both transformbins built; fullhub134PASS/3ignored exit0 (manage-installed-final-6.log), includes encrypted operator saga/promotion. Initial combined runner timed out180s in operator_saga; full rerun with600s completed, no required-CI rerun claim | Initial deploy only; installed update fails closed. Synthetic envelope != real paired-architecture H qualification |
| Actual daemon restart | Prior native saga1PASS (alias-grant-daemon.log) | PhaseC earlier pause/restart timeout→PASS cause UNKNOWN; no clock relaxation/stability claim |
| source_tree/audit/promotion | 15f4d3a build21+admission20+installation4; fd/no-follow source/audit rollback/capacity | Finite trusted-FS profile; promotion owner t_01a210d847e37090 retains stage3/one store |
| Aliases/grants/cutoff | d475461 delegation4+grant4; original signed bytes before projection; *_at cutoff/no-clock canonical-only. e2cd614 real alias install2 included default target | Not full common alias corpus; no authority/deadline extension or historical rewrite |
| CLI packages/enroll/push | 051cd40 CLI16PASS (consumer-final-packages.log); source_tree/current closed record/manage_step; real run/replay2.0 enroll and encrypted push/deploy2 | PhaseB attach/manage client absent; unsigned provenance is local operator assertion |
| Store process death/races | 2c2e9ed manage_store_recovery5PASS/1ignored helper explicitly run4SIGKILLcuts (store-recovery-final-focused.log): retained SQL intent/signed bytes/scope/pins/audit/receipt/winner; writerCAS/nonrewind/expiry rollback | SYNTHETIC executable verifier/data-only Wasm; not queued cogletd/native/wire. Aligned starts != forced SQL order |
| Proto full inventory | b00c185 fullproto136PASS/21FAIL/3ignored exit101;37 top-levelsummaries (manage-common-proto.log/inventory.json excludes child summaries) | PhaseB red accepted_refs19/git_session_iroh2; existing negative coverage retained. e2cd614 library29 is not package green |
| Local proof callers | 051cd40 unsigned build→prepare5→native daemon5 committed/nonzerocompute→independent replayPASS (consumer-helper-smoke.log) | Not hostedUnforged/fixture recapture; originals unchanged |
| Git/hub0 deletion | Router/CLI no old wire; gate/trace/CLI/mock forbidden-pattern search previouslyempty | PhaseD original ALL-crates grep remainsNONEMPTY. Replace historical/runtime consumers first, preserve filesystem Git-tree hashing |
| Locks | e2cd614 eight FULL locked/offline metadata closuresPASS (manage-installed-locks.json); root/factory/HubTransport locks updated for mock rusqlite. root/sim/visualizer/factory/HubTransport/iroh-driver/Unforgeddriver+prepare resolved package inventories retained | Unforged bridge closure fails: actual sibling ../unforged/Cargo.toml absent. Provision real source before final acceptance; never fabricate. Repeat after Git removal |
| Receiver alias subset | c09b5077 runner21PASS/0skip+147 mutants (receiver-final.log); real root/install/native stepzero/hash/compute/originalWAL; input3/helper6 | Four retired fetch inputs ARCHIVED unchanged; common tail absent; earlier pause anomaly UNKNOWN |
| Workspace/CI/finalreview/landing | e2cd614 strict mock+proto alltargetClippy + native-runtimealltargetClippy/fmt/diffPASS exit0 (manage-installed-final-6.log). Separate sa-0-0235ed7b source review APPROVE; sa-0-60d89d2f normative ADR/spec review APPROVE exacte2cd614; neither executed tests | PhaseE fullworkspace/nativePACKAGE/applicableClippy/crossarch/exactheadrequiredCI/wholefinalreview/queue/main ancestry NOT complete. Operator reports621b4eca21failed checks; no cause/waiver/clearance inferred |

## Retained failures and ordered continuation

Initial identical-install assertion corrected to original identity-idempotent
receipt. Real missing-ledger defect fixed without creating Git tables; failed
reports: manage-installed-{first,second}-failure.json. Earlier raw-reset failures
remain in common-suite docs; native anomalies remain UNKNOWN.

A: finish mock log/tail + shared cursors/committed-byte/reopen oracles.
B: attach + full legacy proto/runtime migration with row-mapped negative coverage.
C: queued wire→daemonSIGKILL→sameIDterminalonce, changedWasm/tamper/mixed roots,
preinstall terminalization and persistent generations.
D: custody-safe Git/hub0 deletion, original grepEMPTY, real locked closures.
E: full gates, exactFINALhead review, queue and verifiedlanding.
Original sole writer; no new owners or scope waiver.

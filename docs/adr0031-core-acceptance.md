# ADR-0031 core acceptance ledger

Task `t_01a2104f04bd501f`; PR235 DRAFT / DO NOT MERGE OR DEPLOY.
Original acceptance unchanged. Scoped reviews are NOT whole-card approval.

Current phase **B**. NEXT: implement CLI attach/manage and migrate legacy proto
accepted_refs/git_session plus runtime device_lifecycle/fault_scenarios, with a
row-mapped negative-coverage inventory BEFORE deleting old tests. Do not redo
phase-A preinstall/install/tail or wait on draft CI. Code anchor
`2b676061efdfa7e3815fdcc63bfa5167ce20db61`. Evidence below is in workspace
(repo parent); portable commands/matrices in crate qualification docs. Earlier
anchors/details remain in ledger history.

## Original requirement → named evidence → remaining gap

| Requirement | Source / execution / result | Remaining gap |
|---|---|---|
| Common signed CAS/replay/path/cap/install/tail | 2b67606 `python3 crates/coglet-runtime/tools/manage-preinstall-conformance.py --installed --tail --scratch "$TMPDIR" --output ../manage-tail-common.json`: **50 EACH reference+mock/0skip**, exit0; exact identical unique names/report asserted. 18 preinstall+21 stopped install/CAS+11 tail. Independent OpenSSL signed inputs/raw encrypted iroh, exact originals/tree/generation after original-store reopen | Not native guest, daemon death, new authenticated connection, full router conformance or independent program replay |
| Mock real log producer | 2b67606 own SQLite transaction raw files+canonical JSONL chunks+file lengths+highwater, retained bounded lifetime quotas; full ABI UTF8 paths, split32768, bounded SQL substring sampling. `manage::state::log_tests`4PASS; fullmock**48PASS/0ignored**, exit0 (manage-tail-mock-final.log). SQL fault/pressure rollback, Unicode/order/split/original-reopen/grants/path collisions | Trusted-local stopped boundary, no scheduler/guest/private-data mutation; no rotation API |
| Shared tail | 2b67606 common11: independently derived committed JSONL/order/Unicode/binary, partial cursor, cumulative credit7→41→65536,65536 cap, above-highwater, starvation, original bytes/cursor WAL/SQL reopen, later append, explicit empty/narrow all-history export denial. Production ManageStream reused with per-sample Authority→state scope checks | Reference producer is synthetic Engine→StepHost→actual run_next, not native. Between-frame revocation source reviewed; earlier production iroh tests retain execution proof. See MANAGE_TAIL_QUALIFICATION.md |
| Raw encoded-size refusal | b09f201 manage_session_boundaries4PASS: cap+1/u64max typed, malformed other fields reset, no handler/quarantine, exactcapcredit (manage-common-transport.log) | No actual64MiB upload |
| Runtime manage/hash/manage_step | d475461 lib158/native191 serialPASS (grant-runtime-lib.log/alias-grant-native-lib.log) | B: full runtime PACKAGE lifecycle44/fault1 conversion; library != package |
| Install/staging/code cuts | e2cd614 manage_install_iroh2PASS. Earlier3990a1d/e7e16fe/d475461 native2PASS: actual guest/reopen/start/original aliases (alias-install-final-native.log) | C: mixed legacy-root/current successor, preinstall terminalization, generation uninstall/key rotation; handler reopen != daemon death |
| Mock original custody | e2cd614 own stopped installed files/generation/receipts; state-first SQL mirror after actual mirror failure+revoke+reopen original terminal once and bidirectional method-ID/scope controls2PASS | No autonomous mock retry/daemon claim |
| Filesystem lifecycle fence | e2cd614 filesystem_only_boundary_collision_fences_present_ledgers_and_storage_errors1PASS, protolib29PASS: absent retired ledger optional; malformed present fails closed | B full package; D retire ledger only after replacement coverage |
| Native tail/death | 33d051f production_daemon_patch_install_native_tail_sigkill_resume_and_later_wasm: actual WASI marker/hash/nonzero compute/stable cursor/later guest without another start | C original-ID QUEUED SIGKILL, changedWasm/tamper. Bounded retained stream != product rotation |
| H→signed patch→encrypted deploy | 15f4d3a+successors; e2cd614 both transformbins built, fullhub134PASS/3ignored exit0 (manage-installed-final-6.log), encrypted saga/promotion | Initial deploy only; installed update fails closed. Real paired-architecture H gate still E. First combined180s run interrupted saga;600s rerun passed, no stability claim |
| Daemon restart | Earlier native saga1PASS (alias-grant-daemon.log) | C earlier pause/restart timeout→PASS cause UNKNOWN; no clock relaxation |
| source_tree/audit/promotion | 15f4d3a build21+admission20+installation4: fd/no-follow source/audit rollback/capacity | Finite trusted-FS profile; promotion owner t_01a210d847e37090 retains stage3/one store |
| Alias/grants/cutoff | d475461 delegation4+grant4 original signed bytes before projection, exclusive cutoff/no-clock canonical-only; e2cd614 alias install2 | Not full common alias corpus; no historical rewrite/authority extension |
| CLI packages/enroll/push | 051cd40 CLI16PASS (consumer-final-packages.log): source_tree/current closed record/manage_step; real run/replay2.0 enroll and encrypted push/deploy2 | B attach/manage client absent; unsigned local provenance is operator assertion |
| Store death/races | 2c2e9ed manage_store_recovery5PASS/1ignored helper explicitly run4 SIGKILLcuts (store-recovery-final-focused.log): retained signed request/scope/pins/audit/receipt/winner; independent writer CAS/nonrewind | Synthetic verifier/data-only Wasm, not cogletd/native/wire. Aligned starts != forced SQL order |
| Full proto inventory | b00c185 proto136PASS/21FAIL/3ignored exit101;37 top-level summaries (manage-common-proto.log/inventory.json) | B accepted_refs19/git_session_iroh2 red; retain meaningful equivalent negative coverage before deletion |
| Local proof callers | 051cd40 unsigned build→prepare5→native daemon5 committed/nonzero compute→independent replayPASS (consumer-helper-smoke.log) | Not hosted Unforged/fixture recapture |
| Git/hub0 deletion | Router/CLI no old wire; gate/trace/CLI/mock prior forbidden-pattern search empty | D original ALL-crates grep NONEMPTY. Preserve historical custody and filesystem Git-tree hashing |
| Locks | 2b67606 eight FULL locked/offline metadata closuresPASS (manage-tail-locks.log), direct coglet-fs dep and root/factory/HubTransport lock updates | Real Unforged bridge sibling ../unforged/Cargo.toml absent; never fabricate. Repeat after D |
| Receiver alias subset | c09b5077 runner21PASS/0skip+147 rejected original-evidence mutants; root/install/native stepzero/hash/compute/originalWAL; input3/helper6 | Four retired fetch inputs ARCHIVED unchanged; earlier pause anomaly UNKNOWN |
| Integration/review/landing | 2b67606 strict mock allfeatures+native-runtime alltargetClippy, workspacealltargetcheck/fmt/diffPASS exit0 (manage-tail-{clippy2,native-clippy,workspace}.log). Separate sa-0-8bb04569 APPROVE exact2b67606; independently ran log4/fullmock48/common50EACH, not whole-card | E fullworkspace/nativePACKAGE/applicableClippy/crossarch/exactheadrequiredCI/wholefinalreview/queue/main ancestry NOT complete. Operator3254227 failed checks retained, no diagnosis/waiver/clearance |

## Retained failures / ordered continuation

Initial raw reset, installed identity-idempotent receipt assertion and absent-ledger
failure retained in earlier reports. Native pause/restart anomalies remain UNKNOWN.
This slice initially needed test-only Clippy fixes; data-tail250ms expired after one
frame after reopen, now finite1000ms (empty equality250ms); production clocks and
limits unchanged. Common suite passes are not stability qualification.

A completed for the finite independent stopped-mock/common wire profile above.
B next: attach + full legacy proto/runtime migration, row-mapped negative coverage.
C: queued wire→daemonSIGKILL→sameIDterminalonce, changedWasm/tamper/mixed roots,
preinstall terminalization and persistent generations.
D: custody-safe Git/hub0 deletion, original grepEMPTY, real locked closures.
E: full gates, exactFINALhead review, queue and verified landing.
Original sole writer; no new owners, acceptance waiver or review/CI bypass.

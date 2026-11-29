# ADR-0031 core acceptance ledger

Task `t_01a2104f04bd501f`; PR235 DRAFT / DO NOT MERGE OR DEPLOY.
Original acceptance unchanged; scoped reviews are NOT whole-card approval.

Phase **B OPEN**. Prior source `02b1bc39be6ae797f8bc8f7bcc3f444525580184`.
NEXT: replace remaining retired-validator lifecycle barriers/receipt ledgers, proto
accepted_refs/git_session and full default+native PACKAGE inventories. Attach waits
ADR247 reviewed queue merge: OPEN; no dependent implementation/merge clearance.
Historical evidence: ledger history and crate qualification docs.

## Original requirement → named evidence → remaining gap

Historical rows are not fresh execution. Logs: repo parent; no fullCI clearance.

| Requirement | Named source/evidence | Remaining gap |
|---|---|---|
| Common signed CAS/replay/path/cap/install/tail | 2b67606 `python3 crates/coglet-runtime/tools/manage-preinstall-conformance.py --installed --tail --scratch "$TMPDIR" --output ../manage-tail-common.json`:50 EACH actual reference+mock,0skip,exit0;18preinstall+21installed+11tail. Independent OpenSSL/raw iroh; original receipt/tree/generation reopen | Not native guest, daemon death/new connection or full router conformance |
| Mock log producer | 2b67606 `manage::state::log_tests`4PASS; fullmock48PASS/0ignored. Own SQL files/chunks/highwater transaction; Unicode/invocation order/split32768/pressure+fault rollback/original reopen | Trusted stopped boundary; no guest or rotation API |
| Shared tail | Same11 common tests: exact committed JSONL/Unicode/binary, partial cursor, cumulative7→41→65536credit,cap,highwater,starvation,reopen/later append,all-history grants. MANAGE_TAIL_QUALIFICATION.md | Reference uses synthetic Engine→real run_next, not native; bounded history != rotation |
| Raw encoded-size refusal | b09f201 `manage_session_boundaries`4PASS:cap+1/u64max typed,no handler/quarantine,malformed reset,exact-capcredit | No actual64MiB upload |
| Runtime manage/hash/manage_step | d475461 lib158/native191 serialPASS | Full PACKAGE inventories remain red; lib != package |
| Install/staging/code cuts | e2cd614 `manage_install_iroh`2PASS; earlier native2PASS actual guest/running handler/WAL reopen, original aliases | Mixed historical root/current successor,preinstall terminalization,generation uninstall/key rotation; handler != daemon death |
| Native policy producer migration | 947ed9e `--lib policy_local::reply_tests`:6PASS; closed disjoint patch/historical admissions,tree64/ref40,original vectors+both validators. See policy-schema-unit-final.log | Shape/consistency is NOT signature authentication; actual producer retains verification |
| Receipt retry/recovery migration | Current delta: four original `hub_receipt_{original_push_retry_retains_single_boundary,pending_recovery_selects_current_original_intent,queued_never_applied_without_boundary,survives_restart}` exact tests4PASS EACH default/native,0skip. Real SQL fault/rollback and two distinct original WAL cuts; immutable request/signed bytes/scope/pins/audit; receipt-final-* logs; MANAGE_MIGRATION.md mappings | Handler/WAL reopen, NOT daemon queued-death; remaining validator barriers OPEN |
| Real producer rollback/restart | Fresh947ed9e `RUST_TEST_THREADS=1 cargo test --locked -j2 -p coglet-runtime --features native-engine --test device_lifecycle attestation_matches_applied_generation_after_restart`:1PASS,0ignored,exit0 (policy-schema-native-final.log). Actual signed A→B→A generation3,real guest,original admission/receipts,SIGKILL/reopen; every daemon attest uses shared semantics | Not queued-patch SIGKILL/changed-Wasm activation proof.21-producer run explicitly interrupted after10min; partial named passes not full green |
| Artifact tamper/loss | f920a68 `start_refuses`2PASS EACH default/native; original-WAL signature corruption/loss,unmodified native control,checksum+refused WAL unchanged | Explicit start after reopen, NOT recover_running/daemon tamper proof |
| Mock original custody | e2cd6142PASS: actual post-state/pre-SQL mirror failure+revocation+reopen; original terminal once; scoped/bidirectional method-ID collisions | No autonomous mock retry/daemon claim |
| Filesystem lifecycle fence | e2cd614 `filesystem_only_boundary_collision_fences_present_ledgers_and_storage_errors`1PASS,protolib29PASS | Retired ledger optional when absent,malformed present fails closed; delete only after replacement coverage |
| Native tail/death | 33d051f `production_daemon_patch_install_native_tail_sigkill_resume_and_later_wasm`:real WASI marker/hash/nonzero compute/stable cursor/later guest without another start | Original-ID QUEUED death,changed-Wasm/tamper; no product rotation |
| H→signed patch→encrypted deploy | 15f4d3a+e2cd614 both transformbins; fullhub134PASS/3ignored,encrypted saga/promotion | Initial deploy only; installed update fails closed; real crossarch gate still E. Interrupted180s then600sPASS is not stability |
| source_tree/audit/promotion | build21+admission20+installation4:fd/no-follow/audit rollback+capacity | Finite trusted-FS profile; existing promotion owner retains stage3/one store |
| Alias/grants/cutoff | d475461 delegation4+grant4 original signed bytes before projection,exclusive cutoff/no-clock canonical-only;e2cd614 alias install2;f920a68 direct malformed delegation+valid control default/native | Full common alias corpus open; no historical rewrite/authority extension |
| CLI packages/enroll/push | 051cd40 CLI16PASS; real run/replay2.0 enrollment,encrypted push/deploy2; unsigned build→prepare5→native5→independent replayPASS | Attach waits ADR247; unsigned local provenance != router H qualification |
| Store death/races | 2c2e9ed manage_store_recovery5PASS/1ignored helper explicitly executed4SIGKILLcuts; retained request/scope/pins/audit/receipt/winner | Synthetic verifier/data-only Wasm,not cogletd/native/wire; aligned starts != forced lock ordering |
| Full proto/runtime inventory | f920a68 default proto+runtime519PASS/37FAIL/6ignored(exit101,attachment5221). Fresh02b fullnative PACKAGE1800s watchdog exit124: completed14summaries333PASS/19FAIL/2ignored; lifecycle60PASS/16FAIL. phase-b-native-02b1bc3.log+summary.json | INCOMPLETE package,not green. Legacy barriers/fetch/artifact+frozen replay remain; rerun after conversion |
| Receiver alias subset | c09b5077 frozen runner21PASS/0skip+147rejected evidence mutants; real native stepzero/hash/compute/originalWAL,input3/helper6 | Four retired fetch inputs archived unchanged; earlier pause/restart anomalies UNKNOWN |
| Git/hub0 deletion | Earlier router/CLI/gate/trace/mock pattern inventory empty | D original ALL-crates forbidden grep NONEMPTY. Preserve historical bytes/custody and accepted filesystem Git-tree hashing |
| Locks | 2b67606 eight full locked/offline metadata closuresPASS incl root/factory/HubTransport | Real Unforged sibling absent; never fabricate. Repeat all affected full closures after D |
| Integration/review/landing | Fresh947ed9e strict native alltargetsClippy/fmt/diffPASS (policy-schema-clippy.log). Independent sa-0-c672f20b scoped APPROVE current five-file delta; independently6unitPASS. Earlier reviews in history | E fullworkspace/nativePACKAGE/applicableClippy/crossarch/exact-final-headCI/whole-card separate-session review/queue/main ancestry NOT complete |

## Retained failures and order

947ed9e fixed reproduced strict producer schema refusal; earlier native anomalies
remain UNKNOWN. Fresh02b package reached watchdog124; full qualification still OPEN.

Sweep9d4b222b02b failures retained. Actual apple-check log confirms merged mock
Cargo.toml duplicate sha2:34. Transform-publication log unavailable while overall
run is active; prior compiler-detail gap remains. No blanket waiver/CI clearance.

A finite stopped-mock/common wire profile complete. B still next as above.
C original queued wire→cogletdSIGKILL→sameIDterminalonce,changedWasm/tamper/mixed
roots,preinstall terminalization,generation persistence. D custody-safe Git deletion
and original grepEMPTY+real locks. E full gates,exactFINALhead review,queue/landing.
Sole writer; no new owners,budget reset,acceptance waiver or gate bypass.

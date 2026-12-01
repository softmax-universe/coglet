# M1b.2 acceptance ledger

Owner t_01a2227414d94696, sole writer; original acceptance unchanged. 2026-11-29T22:20Z.
Synthetic only; no private/paid/deploy/ABI0.2/acts. Deploy t_01a221895475b308;
M0c pins t_01a22188d05c86fd. ADR0048 b597ee3296142d6e691cf07fb50b64289aad343d
permits implementation, not privacy. Sole Store/Runtime/trace; hub0 unchanged.
W is original worker-a3 workspace with retained source/RED/evidence.

## Source / review / landing

Fresh W/m1b2-stack-current.json: complete check/thread pages, 253-258 head SUCCESS,
no threads/merges. Reviews are independent reports, not reviewDecision inference.

| PR | exact source | status and independent report |
|---|---|---|
| Coglet253 | 522397285d2240b0c0a01442f3f553a566dd6711 | queue1; review comment7259352363 |
| Coglet254 | f9d198b52f518f50cefdbeacb096e9ed31861f7f | stacked253; comment7259634727 |
| Coglet255 | 3226ddbe1e7ca27234b9cf3c0cad4f31b54c71bd | stacked254; comment7260140492 |
| Coglet256 | 79b7925e9107cd344fb8726680a310aa46b79353 | stacked255; comment7261076400 |
| Coglet257 | 5016bd80cb9cae7ff4e3a7e2a4a70f1482e87e2f | queue2; comment7261715805 |
| Coglet258 | 137b3f227d2fd0e91e7ef6b50592dccd8c37268b | stacked257; comment7262178645 |
| Coglet259 | a07cf1ff7f879ff99bf9b5ff6977ae61e319d953 | DRAFT stacked258; m1b2-production-independent-review.md APPROVE SLICE ONLY |
| BB1100 | 8707ebe7fbc696461d5f470cc43ef4698ac41c1e | OPEN green; sa-0-b816ff29; train waits253 |

253 candidate0a61560746939b2dd0680619d5119950c17e7b94 pending Rust/factory
46312873842 and mac46312873763. 257 enqueued unchanged after exact review/fresh
protection+8green required contexts; readback queue2/null candidate. Retarget only
after prerequisite merge. No catch-up/duplicate intake; candidate CI is not head CI.

## Original clauses -> production entrypoint -> selector -> evidence -> gap

1. Generic guest/index Coglet; product catalogs/prompts/config/guests Baby Bear:
   `sdk/memory/index.rs`, `coglets/memory/src/lib.rs` (257/258), BB8707ebe.
   `compiled_memory_guest_journals_local_write_abort_and_independent_replay`,
   `compiled_memory_guest_refuses_incomplete_pairs_and_impossible_cursor_with_independent_replay`.
   Prior 7host+2native pass; memory-guest-final-review.md and repair logs.
   COMPONENT ONLY; actual configured compiled runner not yet wired.
2. Exact actor/owner/scope/purpose/generation, immutable binding, pre-read union:
   NEW normal-build `coglet_hub::memory_boundary` source a07cf1f; sole Store tables,
   canonical uint64, source fences, grants/history/tombstones, immutable record/intent
   custody, current transaction-bound Authority, append-before-read API and final
   full-union materialization. Existing AF_UNIX `memory.source.bind` and
   `memory.grant.provision/revoke` use real UID + explicit per-source/op/audience
   ceiling, exact receipt/audit transaction; no runtime dependency or second DB.
   Exact selectors in tests/memory_boundary.rs (6), tests/memory_operator.rs
   (`memory_operator_socket_exact_ceiling_receipt_retry_and_actor_spoof`), and
   src/memory_boundary/tests.rs (4). Explicit ignored
   `memory_operator_socket_wrong_uid_process` actually passes; not default proof.
   W/m1b2-production-{implementation,independent-review}.md + evidence dirs retain
   all commands, selectors and RED. Implementer150pass/5ignore, Clippy/fmt,10events;
   independent18pass incl6adversarial and rootUID; parent6Store+1socket+4unit pass.
   Schema18valid/57invalid; full historical BASE checker hub-oid/status failure retained.
   Earlier cfg(test)078f003 prototype/review/clock RED stays separate.
   GAP: actual compiled ingress, RuntimeService WAL/snapshot/trace/crash custody,
   malicious guest and actual provider/cache/manage/debug/read/receipt/status/error/
   trace/archive/shadow export/per-Poll reset fences. API observations are NOT leases.
   Original required selectors still need production compiled equivalents:
   `memory_query_refuses_foreign_owner`, `memory_query_refuses_missing_scope`,
   `memory_query_rechecks_after_wait_and_restart`,
   `memory_query_rejects_stale_generation_and_derived_export`,
   `memory_query_refuses_authorized_id_and_summary_laundering`,
   `memory_write_requires_local_admin_and_preserves_provenance`.
3. Local writes only /data, immutable imports, exact revisions, abort rollback:
   guest258 compiled selectors above; `memory_write_journals_only_own_data` composed
   execution pending. Store record-binding metadata exists, NOT write/update-CAS.
   Guest pair consistency cannot detect both-file loss/consistent rollback; independent
   runtime custody required. Whole-Store rollback not made tamper-resistant.
4. Classified read-only brain/household sync with dispatch credentials, never push:
   trusted host adapter and `brain_sync_never_pushes` real synthetic Git transport,
   independent reopened upstream refs/objects proof NOT implemented. No actual
   brain/health/mail/location/per-person import authorized. No credential URLs/files.
5. Committed llm.complete -> actual gateway -> allocated exact inbox -> compiled reply:
   `RuntimeDeviceHandler` committed_requests, `coglet-llm` typed delivery/recovery256,
   dispatch `AwsSecretStore`254, reflected-secret fence255. Prior realTCP AWS5tests,
   recovery13, component7mode/59path scan; NOT actual configured driver proof.
   GAP: current ABI-LLM grant/generation/revoke serialization, target/trace/step-bound
   pre-I/O intent, stable ID and actual allocated line readback; compiled cogletd +
   TCP fake/rotating AWS success/error/timeout/restart/revoke. Query purpose cannot
   authorize exact-provider disclosure; no cache bypass, paid fallback/retry,
   ambiguous resend or unbounded exposure. Outer runner composes hub/runtime;
   runtime->hub only dev-dependency; avoid production dependency cycle.
6. Ten compiled turns and every original coglet-fs hash independently replayed:
   runtime tests/support/shadow_turn.rs via device_lifecycle, selectors
   `ten_shadow_turns_replay_identical_fs_hashes`,
   `shadow_duplicate_turn_after_restart_does_not_redispatch` (253+BBpin).
   Prior2pass/0fail/0ignore:10turns/20steps/20hashes; native-replay-first.log and
   second proof. Original duplicate RED retained. Product Wasm
   5beb78bf43ce713df52050488af89f3ce2fb30d9d225454d4498bf8ca67308e5 unchanged.
   GAP: final applicable composed rerun, no MockEngine/byte-equality substitute.
7. `secret_store_values_absent_from_retained_artifacts`: original reflected-success
   WAL leak RED retained; prior255 component scan NOT full native proof. GAP actual
   success/error/timeout/restart/revoke /data,/logs,SQLite/WAL,traces,Git inventory,
   positive coverage controls, zero canary occurrences AND zero device/chat acts.
8. Executable deploy/systemd/config ONLY: real native CLI/profile/budgets, encrypted
   preflight, host-only vault/pool ordering, graceful stop/kill; nightly online SQLite
   backup and fresh isolated restore checks actual journal/catalog/blob closure,
   independent replay, close/reopen. NOT implemented. Never live DB copy without WAL,
   automatic activation or rollback of external effects; existing maintenance contract.
9. Final qualification: locked-j2 touched crates+llm/mock, serialDB if touched, strict
   Clippy/fmt, unchanged relevant conformance exact subset/count/skips, isolated
   consumer locked gates if graph changes, actual hosted standalone memory native
   coverage. Prior suites/component approvals are not final tests. Preserve original
   native/featureless target collision failure; isolated bounded targets mandatory.
   GAP exact-head final independent approval + hosted requiredCI + all normal queue/
   train landings + fetched-main ancestry; SAME-CARD acceptance review with immutable
   guest/catalog pins, exact build/start/config/backup commands and trace-receipt seam.
   Source merge is not installed/runtime proof; final live deploy stays original owner.

Next: actual compiled execution with production Store pre-readable dependency/runtime
custody and authenticated ingress; positive/foreign/missing/stale/Pending-revoke/reopen/
rollback tests. No new acceptance owner or fixture substitutes for this gate.

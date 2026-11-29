# M1b.2 acceptance ledger

Owner: t_01a2227414d94696, sole integration writer. All original acceptance remains.
Updated 2026-11-29T20:50Z. Synthetic only; no paid calls, private imports, service
installation, ABI0.2 opening, device/chat acts or automatic restore activation.
Final live pool/vault/deployment owner: t_01a221895475b308. Product schemas/pins:
M0c t_01a22188d05c86fd. ADR0048 merged b597ee3296142d6e691cf07fb50b64289aad343d;
this is implementation authority, not privacy qualification. Existing sole hub
Store/Runtime/trace APIs only; frozen hub0 methods unchanged.

## Source and evidence custody

worker-a3 workspace retains clones, original failures and reviews. Prior tests are
reported checkpoints, not current reruns. This run checked source status/log and
`m1b2-stack-refresh.json` (complete check/thread pages). Independent review reports
remain controlling; null GitHub reviewDecision does not invalidate them.

| PR | exact reviewed source | current state / independent report |
|---|---|---|
| Coglet253 | 522397285d2240b0c0a01442f3f553a566dd6711 | OPEN, head green, queue1 candidate194702869d50e39d7ea8a12246c0c52aaf045c13; Rust46299382882 running; runtime-review-first.txt, comment7259352363 |
| Coglet254 | f9d198b52f518f50cefdbeacb096e9ed31861f7f | OPEN stacked253, head green; AWS exact-head approval sa-0-f55bdd29/comment7259634727 |
| Coglet255 | 3226ddbe1e7ca27234b9cf3c0cad4f31b54c71bd | OPEN stacked254, head green; sa-0-0a2d0b87/comment7260140492 |
| Coglet256 | 79b7925e9107cd344fb8726680a310aa46b79353 | OPEN stacked255, head pending Rust46299426800; gateway-recovery-final-review.md/comment7261076400 |
| Coglet257 | 5016bd80cb9cae7ff4e3a7e2a4a70f1482e87e2f | OPEN main, head pending Rust46303892281; memory-index-independent-review.md/comment7261715805 |
| Coglet258 | 137b3f227d2fd0e91e7ef6b50592dccd8c37268b | OPEN stacked257, head pending Rust46307187334/conformance46307187361; memory-guest-final-review.md/comment7262178645 |
| BB1100 | 8707ebe7fbc696461d5f470cc43ef4698ac41c1e | OPEN, head validate/gitleaks green; product independent APPROVE sa-0-b816ff29; train waits253 landing |

No review threads in bounded inventory. Retarget only after prerequisite lands;
no catch-up merge or duplicate train/queue intake. No merge claimed for these PRs.

## Original clauses -> entrypoint -> selector -> evidence -> gap

1. Generic memory guest/index in Coglet, product policy/catalog in Baby Bear:
   `sdk/memory/index.rs`, `coglets/memory/src/lib.rs` (257/258 above), BB guest
   8707ebe. Existing host guest tests and
   `compiled_memory_guest_journals_local_write_abort_and_independent_replay` plus
   `compiled_memory_guest_refuses_incomplete_pairs_and_impossible_cursor_with_independent_replay`.
   Prior 7 host+2 native pass; repair logs and memory-guest-final-review.md.
   COMPONENT ONLY: sole Store configured production runner not implemented.
2. Current actor/owner/scope/purpose/generation authority, immutable source/record
   binding, pre-readable monotonic target dependency union in existing Store:
   planned `coglet-hub::kernel::memory` and existing Store, no second database.
   Required exact selectors: `memory_query_refuses_foreign_owner`,
   `memory_query_refuses_missing_scope`,
   `memory_query_rechecks_after_wait_and_restart`,
   `memory_query_rejects_stale_generation_and_derived_export`,
   `memory_query_refuses_authorized_id_and_summary_laundering`,
   `memory_write_requires_local_admin_and_preserves_provenance`.
   Source: ADR0048 only. Evidence: none implemented. GAP: compiled positive,
   foreign/missing/stale denials; independent connections, revoke after Pending,
   restart/blocked-poll/consistent rollback; full-union provider/cache/manage/debug/
   receipt/status/trace/shadow export fence. Unsupported private routes stay closed.
3. Local writes only /data, immutable imports, exact revisions, abort rollback:
   guest258 native selector above and `memory_write_journals_only_own_data`
   (composed selector pending). Prior component native proof/replay retained;
   both-file loss/consistent rollback still needs sole Store custody, not guest pair.
4. Read-only classified brain/household sync, dispatch credentials, never push:
   planned trusted host sync; `brain_sync_never_pushes` with real synthetic Git
   transport and independently reopened upstream refs/objects. Not implemented.
   No private health/mail/location/per-person import or real brain read authorized.
5. Committed llm.complete -> real coglet-llm -> exact allocated recorded inbox ->
   compiled guest reply, pool-only and AWS SecretStore at dispatch:
   `RuntimeDeviceHandler` committed_requests, `coglet-llm` delivery/recovery,
   `AwsSecretStore`254. Source256 typed exact recovery and255 reflected-secret fence.
   Prior real TCP AWS5 tests; recovery13 tests; component canary7modes/59paths.
   GAP: production current ABI-LLM authority/generation/revocation serialization,
   target/trace/local-step pre-I/O intent and actual allocated line readback;
   compiled actual cogletd TCP/vault success/error/timeout/restart/revoke tests.
   Dependency placement: outer runner composes hub/runtime; current runtime has hub
   only as dev-dependency (verified by independent source check). Do not introduce
   a production cycle; authority/custody stays hub, actual runner stays outer layer.
   No cache bypass, uncertain resend, automatic fallback/retry or unbounded exposure.
6. Ten compiled turns, provider-disabled independent Runtime::replay per state hash:
   `crates/coglet-runtime/tests/support/shadow_turn.rs` included by device_lifecycle;
   `ten_shadow_turns_replay_identical_fs_hashes`,
   `shadow_duplicate_turn_after_restart_does_not_redispatch` (253 with BB pin).
   Prior focused2pass/0fail/0ignored; 10turns/20steps/20hashes. Original duplicate RED
   and fixes retained; native-replay-first.log + second proof. Product Wasm pin
   5beb78bf43ce713df52050488af89f3ce2fb30d9d225454d4498bf8ca67308e5 unchanged.
   GAP: rerun final composition only when applicable; MockEngine/byte equality no substitute.
7. Secrets absent all retained /data,/logs,SQLite/WAL,traces,Git; zero device/chat acts:
   `secret_store_values_absent_from_retained_artifacts` full composed selector
   pending. Prior255 component TCP/fakeAWS test is NOT full native scan. Preserve
   original reflected-success WAL leak RED. GAP: actual full retained artifact
   inventory, success/error/timeout/restart/revoke, scan positive controls, 0 canaries
   and 0 acts; errors/logs must remain sanitized. No real secret values in fixtures.
8. Executable deploy/systemd/config artifacts only, exact native CLI/profile/budgets,
   encrypted preflight, host-only vault/pool order, graceful stop/kill, nightly online
   SQLite backup; isolated fresh-root restore verifies journal/catalog/blob closure,
   independent replay and close/reopen: planned product config + existing DB
   maintenance contract. Source/selector/evidence NOT implemented. Never copy live
   DB without WAL; backup not activation or external-effect rollback.
9. Final tests/review/landing: locked -j2 touched crates + llm/mock, DB serial suite
   if touched, strict Clippy/fmt, unchanged relevant wire subset/count/skips,
   independent consumers' locked gates if graph changes, actual hosted standalone
   memory native coverage. Prior generic76pass/1paidignore and primaryABI21/0/0 are
   component checkpoints, not final suite. Shared featureless/native target collision
   failure retained; isolated private targets mandatory. Full native third log had
   successful doctests but missing process exit receipt, not invented exit0.
   GAP: all final gates, exact-head independent approval/CI, normal Coglet queue/BB
   train, fetched-main ancestry; SAME-CARD acceptance review with immutable pins,
   real start/config/backup commands and trace-receipt seam. No source merge means
   installed-byte or rollout proof.

Next measurable gate: composed current-authority memory admission and full-union
custody through the existing Store, compiled guest positive/denial/restart controls.
No new acceptance owners and no standalone helper substituted for this gate.

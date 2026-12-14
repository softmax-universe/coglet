# M1b.2 acceptance ledger

Sole integration writer t_61080ba639c143a3 (continuation of t_01a2227414d94696);
original acceptance unchanged. Synthetic fixtures only; no private data, paid calls,
deployment, ABI 0.2 or device/chat acts. Live deploy + [probe] turn stay with
delivery owner t_01a221895475b308. Refreshed 2026-12-01.

## Landed on main (fetched-main ancestry verified)

| PR | content | merge |
|---|---|---|
| 252-259, 262, 263 | memory boundary, AWS SecretStore, reflected-secret fence, gateway recovery, memory guest, integration | before 5f3e1562 |
| 266 | cogletd deploy/systemd, online backup, isolated restore | 313ee1d4 |
| 268 | committed-outbox LLM driver, shadow turns through driver | d8b48da6 |
| 273 | composed retention selector | 926b37f4 |
| 270 | (other card) audited shadow_turn source pin | ed1b8e07 |
| 271 | memory runner: trusted-local writes, brain sync, laundering selectors | bfafabe8 |

Final main for every gate below: bfafabe8f75a34d2df77239711e592e97cd9f682
(tree 2f02e2e0), the exact merge-queue candidate that landed.

Each PR: independent exact-head review (PR comment), required CI green
(rust, python, conformance, docs, go, swift-codegen, apple-check, softmax-mac-gate),
merge queue with expectedHeadOid, jump:false.

## Clauses -> production entrypoint -> selector -> status

1. Generic guest/index Coglet: `coglets/memory` guest (258). Compiled guest selectors
   in `coglets/memory/host/tests/native.rs`. PASS (component + runner composition).
2. Exact actor/owner/scope/purpose/generation, pre-read union: production
   `coglet_hub::memory_boundary` Store + `coglet-memory-runner` (`QueryPlan`,
   `Runner`) with real qualified guest, WAMR, RuntimeService WAL.
   `coglets/memory/runner/tests/compiled.rs` (14): foreign/missing/stale before WAL,
   revoke/expiry/audience after step + restart, every-clock authority loss,
   rollback/missing custody, `memory_query_refuses_authorized_id_and_summary_laundering`
   (ID and local-summary halves), `memory_write_requires_local_admin_and_preserves_provenance`.
   The four cfg(test) `memory_query_*` prototypes in `crates/coglet-hub/src/scoped_memory/tests.rs`
   are NOT production evidence; their production equivalents are the `compiled_query_*`
   tests above. Mutation-checked (union source, binding, CAS, written-source fence).
3. Local writes only own data: `Store::memory_write_admit` (IMMEDIATE txn, binding
   compare, per-ID source immutability, revision CAS, append-only original-ID table,
   union addition + audit). `memory_write_journals_only_own_data`: audit-failure
   rollback, byte-identical initial files, only /data state/candidates change,
   independent `Runtime::replay`. Limitation: write authority reuses Purpose::Query grant.
4. Read-only brain sync: `coglet_memory_runner::brain_sync` fetch-only;
   `tests/brain_sync.rs::brain_sync_never_pushes` real file:// transport, instrumented
   upstream with positive control, fresh-process reads; push mutation fails it.
   No real brain/household import authorized.
5. Committed llm.complete -> gateway -> allocated inbox -> reply: `coglet_llm::driver`
   (268) + receiver coordinator; `crates/coglet-llm/tests/integration/driver.rs`; shadow turns
   drive the production outbox driver.
6. `ten_shadow_turns_replay_identical_fs_hashes`,
   `shadow_duplicate_turn_after_restart_does_not_redispatch`
   (`coglet-runtime --features native-engine --test device_lifecycle`); product
   Wasm 5beb78bf43ce713df52050488af89f3ce2fb30d9d225454d4498bf8ca67308e5.
   Final-main rerun on bfafabe8: both ok (2 passed, 62.8s).
7. `execution::receiver::tests::retention::secret_store_values_absent_from_retained_artifacts`
   (`coglet-runtime --lib`): 8 modes (success, HTTP reject, ambiguous error, HTTP
   timeout, reflected success, AWS CLI error/timeout, revoke before admission), each
   close/reopen; decoded /code,/data,/logs, runtime WAL, SQLite DB/WAL/SHM, exported
   and imported traces, decompressed Git objects before/after repack; raw+hex probes
   per stream, public content controls; 0 canary, 0 actions/dispatch. Two mutations
   (/data, /logs) fail it. Gaps (docs/m1b2-slice-c-retention.md): scripted Engine,
   fixture authorization, service (not process) restart, logs-projection Git only.
8. Deploy/backup: `deploy/cogletd/` (266), `crates/coglet-cli/tests/{deploy,backup}.rs`.
   Units not run under real systemd here.

## Guest pins

The release memory guest embeds absolute checkout and cargo-registry paths (panic
locations), so its sha256 depends on build path. Observed qualified pins:
5641b73e (worker-a3, /tmp/hermes-work/26e8a259), 9fb43629 (worker-a4),
c8cc2dd05c006e5840d3da1989605bd66c5458a917db20936738c79a2244c63e (worker-a3,
/tmp/hermes-work/b6c4eef1; pre-qualify e2c31b43f6317386210eaf83b0dc1a474e74987d1a9978051a01c747ed4306c3).
Tests take the guest via COGLET_MEMORY_WASM; no pin is committed. A deployable
immutable pin needs `--remap-path-prefix` (follow-up, not done). qualify_guest
rewrites in place and is not idempotent: qualify a fresh copy exactly once.

## Final gates

All on final main bfafabe8 (worker-a3, rustc 1.100.0, no debuginfo, private targets):
coglet-transform bins built; locked -j2 coglet-llm+coglet-mock 87/0/1 (ignored =
paid smoke); coglet-hub 134/0/5 (pre-existing ignores); serial coglet-db 81/0/0;
coglet-runtime --lib 143/0/0 incl. retention selector; device_lifecycle 2/0/0;
strict Clippy (hub, runtime, llm, mock, db, all targets, -D warnings) and fmt --all
clean; memory guest tests 7/0/0, host native 1/0/0; runner workspace (not in hosted
CI) 20/0/0 incl. the four slice-A selectors, strict Clippy and fmt clean. Consumer
locks: 21/23 `cargo metadata --locked`; runtime-probe fails identically on prior main,
tests/unforged_proof/bridge needs an out-of-repo checkout. Conformance: hosted
required CI green on the landed candidate (no local wire-runner rerun claimed).
Final-main guest: pre-qualify fb602ad5..., qualified 9f389613... (path-dependent).

## Delivery-owner seams (not executed here)

Build: `cargo build --locked --release -p coglet-runtime --features native-engine --bin cogletd`;
`cargo build --locked --release -p coglet-cli --bin coglet`. Start:
`cogletd --router-service /etc/cogletd/router.json` (systemd unit, preflight).
Backup: `cogletd-backup.sh` -> `coglet backup` + `coglet verify-backup`.
Trace receipt: per-target `trace_archive` dir in router.json targets
(`manage_control.rs::publish_trace_receipt`); after a settled
committed step cogletd writes `<sha256>.trace.json` (0600, atomic rename,
republished on restart/retry, never rewritten); import via `Runtime::import_trace`.

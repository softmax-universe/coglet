# ADR-0031 core acceptance ledger

Task `t_01a2104f04bd501f`; PR #235 is DRAFT / DO NOT MERGE. This ledger tracks
original acceptance, not a replacement acceptance or whole-card approval.
Source increments: receiver/tail baseline `33d051fb4d46bd915389485de0d79c166baff97d`;
real-conflict integration `c27c1e6`; router increment
`15f4d3a11bf99bcc3b51bd1f629384c41f9022f8`.
Evidence directory: task workspace parent of `repo/`; log names below are relative
there. Earlier evidence is indexed in `crates/coglet-runtime/receiver-qualification.md`.

## Requirement → evidence → remaining gap

| Original requirement | Exact source / executed proof | Status / remaining gap |
|---|---|---|
| Plain filesystem patch primitive: signed target/router, current tree CAS, generation, canonical paths and complete encoded-size limit | `3038d55` and later receiver increments; `manage_patch`, authority patch tests; original detailed proof in checkpoint/receiver matrix | Primitive implemented; shared wire conformance against BOTH reference+mock not yet qualified |
| Runtime manage controls / event / current hash | `33d051f`; current receiver matrix; this run default runtime `cargo test --locked -j2 -p coglet-runtime --lib`:157 PASS, native `RUST_TEST_THREADS=1 cargo test --locked -j2 -p coglet-runtime --features native-engine --lib`:190 PASS; `router-final-{runtime-lib,native-lib}.log` exit0 | Full runtime integration inventory still needs conversion, not inferred from library green |
| Initial patch staging consumed by actual install; installed code cut, original receipt and WAL custody | `3990a1d`, `e7e16fe`; named encrypted tests in receiver matrix, earlier scoped review | Mixed historical-root/patch-successor recovery, preinstall revocation/cancel/expiry and generation after uninstall/key rotation still unqualified |
| Logs ordered, durable offsets, bounded authorized tail across actual cogletd restart | `33d051f`; native `production_daemon_patch_install_native_tail_sigkill_resume_and_later_wasm`, earlier exact-head proof and matrix | Earlier proof, not rerun this increment. Stream retains history; product rotation unqualified. Queued-original-ID patch SIGKILL and changed-Wasm/tampered-artifact daemon proofs remain |
| Qualified H build → signed manage.patch → actual encrypted deploy | `15f4d3a`; `cargo build --locked -j2 -p coglet-transform --bins`; full hub package134 PASS/3 ignored, exit0 `router-final-hub.log`; build21, saga2, promotion admission20 + installation4 are included | Initial deployment only: absent base; installed updates fail closed. Finite exact-source/output profile and test-only synthetic CI envelope do NOT qualify production paired cross-architecture H artifacts |
| Real cogletd deploy and restart | `15f4d3a`; explicitly built native daemon; `COGLET_TEST_COGLETD=<absolute target/debug/cogletd> cargo test --locked -j2 -p coglet-hub --test operator_saga operator_cogletd_deploy_running_stop_status -- --ignored --exact`: parent1 PASS (`router-parent-native-saga.log`) | Independent review run first FAILED restart connection timeout at operator_saga:679, subsequent run PASS. Cause unknown; do NOT report clean native restart qualification. Preserve anomaly until diagnosed; successful retry does not erase failure |
| Current source_tree provenance and signing custody | `15f4d3a`; build21 includes current provenance2.0, current generation/method control, SQL-writer authority, immutable reopen/retry, audit rollback, capacity refusal; transform admission7 PASS (`router-parent-admission.log`) | Source capture fd-relative/no-follow/nonblocking, 1024 entries/256 files/64KiB each/1MiB total/depth8/10s checks; encoded publication metadata separately capped1MiB before router signing. Not arbitrary toolchain qualification |
| Source reader adversarial bounds | `15f4d3a`; source_walk_bounds_empty_directory_breadth RED exit101 (`router-source-breadth-red.log`) then GREEN; fd-custody replacement/FIFO/nested-link tests PASS in hub lib15 | Opened-fd checks, not a hard deadline guarantee for a hostile network filesystem; configured root parents are trusted provisioning |
| Promotion consumers converted without extra store or stage3 bypass | `15f4d3a`; admission20 and installation4 PASS; signed Patch/base snapshot/digest/executable-policy negatives | Trusted preparation-hook signing durability/reservation, dispatch/runtime receipt and attestation remain producer owner `t_01a210d847e37090`. Admission never means activation; stage2→stage3/one-adapter gate unchanged |
| CLI push/attach, mock, gate, trace, status; signed delegation aliases verify ORIGINAL bytes before normalization and exact expiry | `15f4d3a` converts operator push/deploy CLI source_tree; CLI operator2 PASS (`router-final-cli.log`); schema49valid/157invalid controls PASS | Offline CLI build still legacy provenance; attach/mock/gate/trace and full signed alias/grant consumer conversion remain |
| Delete Git control plane/deps/subprocesses and transitional hub0, keep historical immutable records and accepted filesystem Git-tree hashing | Router builder/saga now no Git subprocess/wire. Old artifact and saga formats refuse reinterpretation; original bytes unchanged | Runtime/proto/mock/CLI legacy paths remain. Original forbidden grep is NOT empty; no exception or deletion-complete claim |
| Lockfile closure | `c27c1e6` regenerated two actual conflicts exactly matching fetched main. Full `cargo metadata --locked --offline --format-version 1` PASS for root, sim/native, visualizer/native, factory, Softmax HubTransport, conformance/iroh-driver, unforged driver | Extra new-main unforged bridge/prepare need separately provisioned sibling Unforged checkout; bridge metadata refused missing `../unforged/Cargo.toml`. Relevant seven checked without --no-deps; repeat after dependency deletion |
| Full required build/test/CI/review/merge gates | `15f4d3a`: workspace all-target check exit0, strict default hub/proto/transform/CLI all-target Clippy exit0, native runtime all-target Clippy exit0; fmt/diff exit0. `router-final-{workspace-check,clippy3,native-clippy}.log`. Proto lib28 PASS | Full `cargo test --workspace --locked`, serial full native PACKAGE, current shared conformance, required hosted checks and final whole-card exact-head review NOT green/complete. Prior runtime lifecycle44+fault1 and six legacy proto integration targets still unresolved |

## Integration and review disposition

Fresh-main isolation found only `tests/unforged_proof/driver/Cargo.lock` and
`tools/visualizer/native/Cargo.lock` conflicted. Merged actual main (no catch-up
force push), regenerated with Cargo; both equal main after closure refresh.
New main's WAL capture regression2 PASS. No historical runtime records rewritten.

Separate review session `sa-0-6bd777c7` approved the bounded `15f4d3a` code increment
(no concrete new P1/P2), independently ran hub lib15/build21/saga2/admission20/
installation4, transform7, proto28, CLI2 and schema controls. It reported the native
restart FAIL→PASS above. This is NOT final whole-card approval or CI/merge consent.

## Ordered remaining work (same original owner)

1. Diagnose retained native restart anomaly and reconcile remaining stale promotion
   documentation only within accepted ADRs; no stage3/backend qualification claim.
2. Finish mock/CLI/gate/trace/status and exact signed alias consumers; convert six
   legacy proto integration targets and runtime lifecycle/fault cases, retaining
   equivalent security/recovery coverage; run common reference+mock fixtures.
3. Complete actual queued-original-ID daemon crash, changed-module/tamper,
   mixed-history and generation/revocation recovery proofs before Git removal.
4. Delete obsolete Git control plane and hub0/dual types, refresh all affected
   locks, require original forbidden grep empty; never rewrite historical custody.
5. Full workspace/native package/Clippy/fmt/CI on final head, genuine independent
   whole-card exact-head review, required merge queue, terminal MERGED/main ancestry.

No acceptance row is closed by a helper review, compilation-only run, ignored
selector, paired-architecture stub, accepted receipt, queue entry or draft PR.

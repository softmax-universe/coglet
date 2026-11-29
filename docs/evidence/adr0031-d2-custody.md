# ADR0031 D2 — read-only historical custody

Observed 2026-11-29T14:00:03+00:00 on hermes-worker-a3.
Source `8094c1da9c92784d10515b26b3bac286a993a64a` (deletion b28f4cc,
schema repair8094c1d), parent `2108ef74c0bc5078d1276db0a8a97d86c014ac49`.
PR235 remains DRAFT / no merge or deployment. Scoped review is not final approval.

## Delivered

Removed all old AcceptedRefStore admission/precheck/CAS/observation/mutation and
queued completion APIs, their preinstall/installed modules, and both runtime old
queued-transfer completion drivers. Removed their now-unused retained-bundle copy.
The store retains only artifact/receipt readers and historical schema protection.
No original signed artifact, SQL/WAL record, audit, receipt or intent is rewritten.
Genuine historical root/intermediate validation and four code_recovery controls
remain unchanged. Current manage.patch autonomous recovery remains; its shared
sync_code_fence moved intact into manage_patch_receiver. Receiver recovery remains.

Before spawning recovery tasks, exposing endpoints or admitting a guest, the actual
DeviceHandler constructor checks its pinned router/targets under the SAME Authority
SQL writer. An unresolved retired original or malformed historical ledger refuses
startup without completing it, creating a boundary or borrowing renewed manage
authority. This is fail-closed retention, NOT completion/migration of an old queued
operation. Original SQL can be reopened and inspected without silent disappearance.
Explicit recovery remains outside the removed live wire; no new API was invented.

Five named `retired_queue_gate_*` storage tests cover original immutable queued
custody and reopen, valid terminal unchanged receipts, absent/malformed ledgers,
terminal-shaped schema corruption and an actual SQLITE_BUSY-observed two-writer
ordering. The runtime `retired_queued_original_blocks_handler_before_recovery_tasks`
uses original reopened SQL, preserves bytes/digest/request/bundle/receipt, verifies
no WAL/private staging or patch effects, and checks valid-applied/four-column
schema corruption through the production constructor. These are local storage/
handler controls, NOT daemon-death or native guest proof.

## Independent review and repair

Separate execution sa-0-eed0b7bb requested changes on exact b28f4cc: terminal-shaped
values could conceal a malformed four-column ledger. Parent independently ran the
SQLite reproduction. Repaired8094 verifies table kind, required columns/types,
NOT NULL/compound PK and audit FK under the writer before scanning receipt values.
Regressions include four malformed-schema variants with valid terminal payloads
through the exact constructor, plus actual reopened DeviceHandler refusal.

New separate execution sa-0-1dde9c2d APPROVE exact8094 bounded D2, no actionable
findings. It independently reported9retention+1handler tests passing via compiled
binaries. Its extra historical-recovery invocation unexpectedly launched an
internal Cargo prerequisite despite the no-Cargo instruction; all4 failed rustup
setup before validation and are NOT passing evidence. Parent final serial library
runs independently executed all4 historical-recovery tests successfully. Parent
source remained fixed throughout all qualification; no reviewer edits or pushes.

## Fresh final source execution

Portable raw logs, commands, UTC start/end/exit, parsed summary inventories and
SHA256 hashes are in sibling `adr0031-d2-custody/summary.json`.
Final run explicitly uses **RUST_TEST_THREADS=1**; no production deadline changed.

| Command | Actual final result |
|---|---|
| full `cargo test --locked -j2 -p coglet-proto --no-fail-fast` |154PASS/0FAIL/1ignored,0filtered,35summaries |
| runtime `--lib`, default/native-engine |167/200PASS,0FAIL/ignore/filter EACH |
| runtime device_lifecycle installed_push_crash_reconciles_exactly_once, default/native |1PASS EACH,46/77filtered; actual encrypted original queued operation/owned daemon death/restart |
| full hub+CLI+mock packages |233PASS/0FAIL/3ignored,0filtered,56summaries |
| strict all-target Clippy proto/runtime/hub/CLI + native runtime |exit0 EACH |
| fmt/diff |exit0 |
| BOTH transform bins and current manage_preinstall_peer build |exit0 |
| SAME common `--installed --tail` raw-wire corpus |50 unique named cases EACH reference/mock,0skip,identical inventories,exit0 |

Common bridge uses its documented synthetic Engine/independent mock, not native
execution. Existing package helper ignores unchanged; focused real queued-death
proof does not imply full native PACKAGE or whole-card qualification.

Retained failures are NOT erased: b28 parallel baseline had153proto/167+200libs/
233consumers passing. On8094 the parallel full default library had166PASS/1FAIL:
production_installed_patch_cas_private_files_and_interrupted_sql_mirror failed at
initial hub.enroll with stream reset code1, BEFORE any patch call. Isolated exact
same test passed, then final complete serial library passed. Cause remains UNKNOWN,
not fixed or proven stable by changing test scheduling. Logs retained separately in
`adr0031-d2-before-schema/` and `adr0031-d2-parallel-failure/`, including isolated
retry. E must resolve/qualify this alongside earlier Mac enrollment/cancellation
UNKNOWNs. No CI waiver, timeout inflation or full-green claim.

## One next gate: D3 schema/pin/dependency reduction

Original forbidden grep still **157 lines / 33 files**, NONEMPTY (raw census and
per-file counts in final summary). D2 removed9lines/3files, not the whole gate.
Next remove transitional hub0/dual types and obsolete dependencies while preserving
bounded genuine historical artifact/authentication and original byte custody.
Current store constructor still installs/protects old schema; receipt readers still
reference original method authority. Do not simply drop those ledgers, translate
old grants to manage authority, rewrite signed bytes or conceal strings by joining
them. Keep unknown/retired operations fail-closed, with no old completion API.

Consumers to inspect: proto authority/signing/git_metadata/validator tree; runtime
profile_codec/hash_upgrade/journal/database and retained root/build-record paths;
hub build/operator; coglet-db/Unforged driver. The schema pin includes old ABI and
surface families, not only Git, so current-type substitution requires preserving
immutable legacy archive validation. Keep original mixed-history four tests and
unknown-attempt/detached/collision fences. Refresh ACTUAL nested lockfile census and
all full locked/offline metadata closures; provision REAL Unforged sibling if
needed, never fabricate one. D's original ALL-crates grep must eventually be empty.

C2 unsupported uninstall/keyrotation interpretation remains OPEN (owner ask52783),
not waived. E unchanged: final unfiltered workspace/full serial native PACKAGE,
common/real-iroh/daemon/paired-architecture/strictClippy, correct-head hosted CI
failure diagnosis, exactFINAL independent WHOLE-card approval, required CI, native
merge queue and main ancestry. Keep PR235 draft until original gates pass. No new
owner/cards/worktrees or deployment; no live job retained after this slice.

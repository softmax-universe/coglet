# C1 — durable preinstall cancellation

PR235 remains OPEN+DRAFT. This closes only C1, not C2/D/E or whole-card review.
Production source `907da8256ce7a3c2926b0ec7365d3d4e9a34075c`;
final test-only head `3a5518bf9e5d65fbe9163b413c43cb368cfb90ca`.
Observed on hermes-worker-a3, 2026-11-29 UTC. Portable raw logs, hashes,
last-write timestamps and parsed per-target summaries are in
[`adr0031-c-cancel/`](adr0031-c-cancel/). Last-write timestamps are NOT invented
command start times. Terminal exit statuses below were observed directly from
the actual tool invocations; raw logs retain successful and failed experiments.

## Delivered contract

`PatchStore::cancel_preinstall` owns a permanent immutable cancellation-intent
ledger. The immediate Authority SQL writer serializes install/completion/cancel.
Current hub.cancel AND original manage.patch scope/grants, signed delegation,
device and generation pins, fresh trusted time, responder deadline and proven
absence of installed runtime are required. Unknown/foreign original IDs return
no record; the foreign-ticket case is provisioned BOTH permissions. Unknown WAL
or time cannot terminalize work. Known installed SQL patch custody never falls
through to a WAL receiver cancellation.

Original signed bytes/request/digest/pins remain unchanged. Original cancelled
audit+receipt and cancellation ID/intent/result commit atomically, with no staged
code, watermark or private namespace. Receipt/audit/cancellation-insert faults
roll back together. Exact retries recover the original receipt (whose ID is the
original patch ID), excluding only timeout from intent, without checking absence
or performing another effect. Changed intent conflicts. New cancellation IDs
cannot cancel a terminal original. Retained IDs never evict/recycle. The 4096
cancellation-record bound refuses before changing original state; exact retries
remain valid while full. SQL patch, historical admission and lifecycle/WAL ID
fences include the cancellation ledger. Production hub.receipt independently
polls both original and cancellation IDs, with fresh original-method authority.

## Executed qualification (all final commands exit 0)

| Command / named gate | Actual result | Raw evidence |
|---|---|---|
| `cargo test --locked -j2 -p coglet-proto --no-fail-fast` | **147 pass,0 fail,1 ignored,0 filtered;35 summaries** | c-cancel-full-proto-final.log |
| `cargo test --locked -j2 -p coglet-proto --lib cancellation` | 6 pass,0 fail,32 filtered | c-cancel-store-final.log |
| `cargo test --locked -j2 -p coglet-runtime --test device_lifecycle preinstall_cancel`, `RUST_TEST_THREADS=1` | 1 pass,0 fail,45 filtered | c-cancel-wire-default3.log |
| preceding command with `--features native-engine` | 1 pass,0 fail,76 filtered | c-cancel-wire-native.log |
| `cargo test --locked -j2 -p coglet-runtime --lib` |165 pass,0 fail/ignore/filter| c-cancel-runtime-lib.log |
| preceding library command with `--features native-engine`, `RUST_TEST_THREADS=1` |198 pass,0 fail/ignore/filter| c-cancel-runtime-lib-native.log |
| `cargo test --locked -j2 -p coglet-mock --no-fail-fast` |48 pass,0 fail/ignore/filter;9 summaries| c-cancel-full-mock.log |
| Build `manage_preinstall_peer`, run `manage-preinstall-conformance.py --installed --tail` |50 named checks EACH reference/mock,0 skip| common.json,c-cancel-common.log |
| Strict `cargo clippy --locked -j2 -p coglet-proto -p coglet-runtime --all-targets -- -D warnings`; runtime native equivalent; final proto equivalent |PASS| c-cancel-clippy*.log |
| `cargo fmt --all`, `git diff --check` |PASS| observed command exit0 |

The seven new store tests include original-intent retention, two SQL rollback
seams, 12 authority/time/absence/liveness refusals, fully authorized foreign vs
unknown lookup, original-store reopen/cross-method fencing, capacity4095→4096,
and forced two-writer completion-first/cancel-first. The final ordering test
waits for a per-connection SQLite busy_handler marker before releasing the
winning writer; this observes REAL contention, not merely aligned starts.
Capacity fill rows are explicitly synthetic pressure fixtures, NOT signed
operation provenance evidence. The ordinary proto ignore is the existing
`patch_crash_child` helper, explicitly selected by its ordinary crash tests; it is not
a skipped cancellation test.

Named actual encrypted test:
`preinstall_cancel::preinstall_cancel_original_queued_patch_retries_receipts_and_reopen`.
A real SQL completion fault retains the original genuinely queued patch while
allowing cancellation's independent terminal transaction. It verifies unchanged
signed original/audit, actual wire denial for foreign/unknown, cancelled original
and cancel-ID polling, exact/changed retries, two original-store handler reopens,
no private state/staging/watermark, denied installation of cancelled staging,
cancel-ID reuse as patch conflict, and NEW root success at the same generation.
Revoking only hub.cancel scope denies its retry/poll while the original patch
receipt remains independently readable.

This is encrypted production receiver/SQL and handler-reopen qualification,
NOT cogletd death or native guest execution. Prior separate daemon/changed-Wasm/
tamper evidence remains retained, not rerun here. No production fault switch,
clock inflation, synthetic terminal receipt, Git wire restoration or spec change.

## Independent scoped review

Separate execution `sa-0-032c88f9` approved exact907da82; independently ran the
initial5 cancellation-module tests +1 intent test +named wire test in BOTH builds.
It noted the missing capacity-boundary test. Final test-only commit adds that
coverage plus actual SQLite-contention observation.

NEW separate execution `sa-0-bd0981a6` approved exact**3a5518bf9e5d65fbe9163b413c43cb368cfb90ca**,
reviewed the full ten-file delta against38aca1e and unchanged production, and
independently ran the current built proto lib binary filter `cancel`: **7 pass,
0 fail,exit0**. Its actual log is retained as independent-review-tests.log.
No blocking findings. Neither approval covers the whole migration or landing.

## Retained RED / corrected experiments

- c-cancel-red.log: deliberate new-API RED, compiler reports missing
  cancel_preinstall before implementation (exit101).
- c-cancel-wire-default.log: test module declared before parent-local timed!
  macro; compile refusal, not a runtime failure (exit101). Moved module after
  macro definition; no product change.
- c-cancel-wire-default2.log: wrong fixture request_with signature (exit101).
  Corrected by constructing the existing request and changing ticket only.
- c-cancel-full-proto.log: earlier146 pass/1ignored, superseded only by the
  extra final capacity test147 pass. Do not sum repeated inventories.

## Single next gate: C2 lifetime, not B/store setup

C2 remains OPEN. Actual supported local Authority transitions are
`revoke_delegation`, `replace_delegation` (strictly higher generation and optional
new device binding), `revoke_peer`, enrollment/provisioning and original-store
reopen. `PatchStore` staging/watermarks use retained `(hub,target)` scope;
delegation replacement never deletes them. This run's fresh all-crates function
inventory found no uninstall, key-rotation or reprovision API; hub-protocol has no
such wire methods. This is an evidence-backed missing interpretation, NOT a PASS
for fictional lifecycle methods. Next demonstrate anti-replay across supported
local transitions and actual store reopen; obtain the owning orchestrator's
interpretation of unsupported uninstall/key-rotation language without weakening
original acceptance. Keep unsupported cases explicitly open meanwhile.

Then D obsolete Git/dependencies/hub0/forbidden-grep+real nested-lock census; E
fixed final-head full packages/workspace/common/deploy/daemon/crossarch/hosted CI,
independent WHOLE-card review and merge queue/main ancestry. Earlier Mac enrollment/
cancellation CI remains unresolved, not explained by these Linux receiver tests.

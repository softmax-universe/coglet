# ADR0031 D1: retired Git transport and publication receiver deletion

Observed 2026-11-29T13:24:15+00:00, hermes-worker-a3.
Source `1243eac86c7db907b8cc2a4b1385de822775284a`, parent `391e731`.
PR235 OPEN+DRAFT: exact remote branch+GitHub readback after push.
No whole-card approval, required-CI clearance, merge or deployment.

## Delivered scope

Deleted transitional OperationHandler Git hook, GitStream, FetchHandler,
ReceivedTransfer, FetchResult and Session's old push/fetch APIs. Session was
already current-schema-only: none of those responder hooks was dispatched by
current framing. Deleted runtime's obsolete handler implementation and
receiver_fetch.rs; removed PublishedSnapshot and TargetPin.fetch_snapshots,
plus every empty constructor field in runtime/hub/CLI consumers. Local operator
configuration now rejects that obsolete field explicitly, rather than silently
retaining a nonfunctional publication surface. No old wire was restored.

Scheduler private counters now say manage_stream; current patch/tail retain the
same shared two-slot allowance. Old scheduler push/fetch test was migrated to the
actual patch/tail methods with all byte/control-budget and slot-release assertions
preserved; no negative case deleted. Added
`device::tests::target_pin_refuses_removed_publication_configuration` with a
current-config success control and exact removed-field rejection.

No historical SQL/WAL/artifact bytes, accepted-ref store or validators changed.
No dependency or lockfile change. Original filesystem Git-tree hashing remains.
Prior obsolete-wire test mapping is in docs/evidence/adr0031-b2/mapping.md;
removed code-export behavior is ARCHIVED, not tail-log PASS.

## Fresh execution (all exits 0 unless explicitly noted)

Raw logs + parsed outer summaries/counts/hashes: sibling `adr0031-d1-transport/`.

| Command | Actual result |
|---|---|
| `cargo test --locked -j2 -p coglet-proto` |149PASS/0FAIL/1ignored/0filtered,35outer summaries |
| runtime `--lib`, default |166PASS/0FAIL/0ignored/0filtered |
| runtime `--features native-engine --lib` |199PASS/0FAIL/0ignored/0filtered |
| runtime `--test device_lifecycle generation_lifetime`, default/native |1PASS EACH,46/77filtered respectively |
| Build BOTH transform bins |PASS |
| Build current manage_preinstall_peer, common `--installed --tail` corpus |50 named cases EACH reference/mock,0skip; identical unique case inventories asserted in code |
| `cargo test --locked -j2 -p coglet-hub --test operator_saga` |2PASS/0FAIL/1ignored/0filtered; actual encrypted production patch deploy |
| `cargo test --locked -j2 -p coglet-hub -p coglet-cli -p coglet-mock` |233PASS/0FAIL/3ignored/0filtered,56outer summaries |
| strict all-target Clippy proto/runtime/hub/CLI and native runtime |PASS |
| fmt + diff check |PASS |

These are scoped package/library/real-wire regressions, NOT final workspace/full
runtime PACKAGE/native whole-card qualification. Existing ignored helper/artifact
cases are unchanged. Common test bridge uses its documented synthetic Engine
on reference and independent durable mock, NOT native/daemon qualification.
The first common invocation failed before launching a peer because its explicitly
chosen private scratch parent directory did not exist. Created that directory;
final corpus exit0. Retained d1-common.log is the failure, NOT pass evidence.

## Independent exact-source review

Separate execution `sa-0-7665db5c`, source full1243 SHA above vs391e731:
**PASS/APPROVE bounded D1, no blocking findings**. Reviewer independently ran
proto scheduler/signing/manage-delegation-aliases/manage-stream/session-boundary
targets, the new config refusal and all four genuine code_recovery tests.
Initial recovery filter selected zero; reviewer corrected it and executed four,
not counted the zero selection. No edits or pushes by reviewer.
Earlier route `sa-0-0d3838c2` failed billing402 before any review; dynamic
capability-class retry succeeded without concrete pin or budget/config change.
Scoped D1 review is NOT whole-card/final PR235 approval.

## Deletion gate still OPEN; one next D2 action

Original forbidden grep before182lines/41files, after166lines/36files.
Machine-parsed per-path inventories retained. NONEMPTY, not acceptance satisfied.
The bulk remaining matches are historical policy vectors and hub0 schema, plus
accepted_refs mutators, historical scope/recovery and stale docs/negative fixtures.
Do not hide strings with concatenation or rewrite signed historical records to
manufacture grep-green.

NEXT: reduce legacy accepted-ref/old queued recovery surface to bounded
historical authentication/custody, replacing its live mutation APIs BEFORE
hub0 deletion. The freshly read consumer graph is:

- device.rs still owns AcceptedRefStore; recover_setup authenticates genuine
  historical root/intermediate signed artifact via installed_bundle. KEEP this
  authentication and the four code_recovery tests incl concurrent history cut.
- initial_push.rs::resume_initial_pushes calls finish_initial_pushes at startup;
  the latter currently inventories AcceptedRefStore::pending_pushes, revalidates
  old bundles and invokes complete_preinstall_push. With installed setup it calls
  installed_push.rs::finish_installed_pushes, which loops pending_installed_pushes
  and reconcile_installed_push -> RuntimeService.complete_code_revision.
  These are OLD Git-control effects, not current patch recovery. Current patch
  has its own autonomous driver. Do not accidentally delete current driver/fences.
- installed_push.rs::sync_code_fence is shared by current patch code and must
  remain (or move into its proper current module) under same Authority writer.
- receipt.rs retains historical SQL/WAL lookups and original-scope nondisclosure;
  runtime_boundary operation collision checks intentionally tolerate absent
  retired tables but fail closed on malformed PRESENT tables. Keep original
  IDs/receipts/pins/audit and unknown-attempt fencing through reduction.
- Legacy accepted_refs preinstall/installed mutation helpers are exported; no
  current transport can reach them after D1. Historical pending rows must never
  become fresh manage.patch authority or disappear silently; preserve durable
  fail-closed unresolved/terminal custody under the original writer domain.

Then remove transitional hub0/dual types and obsolete Git-only dependencies,
isolate the bounded genuine historical artifact verifier, update compliant
identifiers/docs/fixtures without changing old signed bytes. Current oldschema
aliases remain in runtime/proto/hub Cargo.toml plus coglet-db and Unforged driver;
actual full locked/offline metadata closure for every nested lock is required,
with REAL Unforged sibling if needed. Never fabricate a sibling crate.

C2 unsupported uninstall/keyrotation interpretation remains explicitly OPEN
(owner ask52783), not a gap closed by D1. Earlier pause/restart UNKNOWN and Apple
CI failures remain OPEN. E unchanged: final unfiltered workspace/full serial
native PACKAGE/common/real-iroh/daemon/pairedarchitecture/strictClippy/exacthead
hosted checks, independent exactFINAL WHOLE-card approval, native merge queue and
main ancestry. No duplicate owner, acceptance waiver or deployment.

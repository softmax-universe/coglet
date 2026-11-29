# C2 same-identity generation custody (owner ruling applied)

Source `49d8dddf87492165345e212bb6cf908674e726f4`, parent
`87b685be393f092372fac33ef7043f1e2eed8437`; observed on
`hermes-worker-a3` 2026-11-29. PR235 remains DRAFT/no merge/deploy.
This is a scoped C2 repair/qualification, not whole-card approval or hosted CI.

## Governing interpretation

Owning-chat ruling on original task (canonical comment after273145, worker-local
newest ruling read this run): spec/hub-protocol.md374-377 is a SAME pinned-router /
target nonreset invariant, not a requirement to invent uninstall/keyrotation RPCs.
Ordinary renewal/re-enrollment/device replacement is NOT explicit reprovision.
Unavailable operations are NOT SUPPORTED, never PASS. Existing supported paths and
custody are enumerated below; immutable original signed bytes and receipts stay.

## Finding and repair

Real RED `red-assertions.log`: three tests fail because deleted staging reaches
verification with a zero floor, original SQL reopens after lost rows, and missing
schema is silently recreated. No synthetic method or grant is involved.

The repair checks required patch table column/type/NOT NULL/compound-PK structure
and exact required retention triggers BEFORE schema creation on an existing
partial store. Tables are compared structurally, so a legitimate SQLite rename
roundtrip does not fail solely because SQLite quoted its restored name. Additional
fault-only triggers do not erase required guards. No schema repair/migration or
original-row rewrite occurs on refusal.

In the existing Authority IMMEDIATE SQL writer domain, mutable summary highwater
must equal the Rust-uint64 maximum of immutable APPLIED audit witnesses. Each
terminal operation has matching audit/digest/outcome, each audit has its original
operation/receipt, and staging references its matching applied generation/revision.
Missing/regressed/non-numeric or fabricated summaries, orphan/missing audit and
queued-with-terminal-audit custody refuse storage/unavailable before a new effect.
FAILED/cancelled high-generation requests do not consume code generations.
Fresh never-applied custody legitimately has floor zero. Installed completion's
original WAL receipt is still consulted before fresh authority/effect admission;
interrupted WAL-success/SQL-mirror recovery after revocation remains tested.

Startup checks every retained pair before service/recovery admission; completion
and install recheck same-pair custody under the writer, not just at startup.
Metadata scans are streamed; they do not re-decode all signed patches. This is not
a claim of constant-time startup: current operation/audit indexes lead with peer,
and many targets for one peer can multiply scans. No performance limit was raised.

## Supported path census and state ownership

| Reachable path | Durable owner / generation consequence | Evidence / disposition |
|---|---|---|
| Initial signed root; later root staging | receiver Authority SQL: operations/audit/staging | Existing real wire lifetime test41→42; lower/equal refused after original SQL reopen |
| First install; stopped installed successor | installed managed WAL plus Authority SQL mirror; retained root staging not deleted | Same wire test installs42, stop/reopen, rejects42 and applies43; original WAL reopen/tree/gen/original audit exact |
| Start/stop/pause/step/restart | managed WAL identity/code history; no SQL generation deletion path | device.rs lifecycle dispatch and original_setup; existing native queued death/changed-Wasm/tamper proofs, final-head E rerun still required |
| Delegation revoke, higher signed replacement, changed device binding | authority/delegation.rs retained binding/tombstone, NOT patch tables | Existing store lifetime41→42 with actual changed device; same original router/target/SQL; old ID cannot borrow new pins |
| Peer revoke, invite/enroll, exact scope provisioning | authority.rs peers/grants/scopes only; no patch-row retirement | Existing real receiver lifetime actual revoked-peer null-enroll denial, invite/re-enroll/new scope generation, original SQL and same target; replay40/41 denied,42 allowed |
| Local grant tombstone/provision | authority/operator.rs revoke_grant_in_at/configure_grant_in; exact grant rows only | Source reachability/call census; renewal affects authority, not code watermark; peer renewal wire control above |
| End ticket / expire scope/delegation | authority.rs end_ticket and delegation verification; receipts/history retained | Existing cancellation/authority-loss/expiry tests in complete proto package; no generation reset DML |
| Router register/recover_registration | hub kernel registry/provisioning/audit; shared Authority accepts/replaces higher delegation | kernel.rs468-558; repeated register identical or conflict, pending recovery same policy/device+higher signed delegation. Not a reset/reprovision producer; does not delete receiver patch SQL/WAL |
| Local observation mapping retirement/replacement | router private-result rows + permanent observation receipts | ADR0047 local observation custody only, not coglet uninstall/code-generation reset |
| CLI identity-new/enroll/deploy/push/status/stop | generated device identity, explicit router provisioning, same receiver stores | cli main/enrollment closed commands; no same-pair reset operation |
| Uninstall/reinstall/removal RPC or CLI | none in closed runtime method dispatch / local operator catalog / CLI command enum | NOT SUPPORTED; stop is not uninstall; install retry is not removal/reinstall |
| Same-pair router/coglet key rotation / explicit code-generation reprovision | no supported reset lifecycle boundary | NOT SUPPORTED. New pinned router or coglet key-derived target is a different pair, not old-pair proof. Device-binding replacement is exercised separately above |

The full source census found no production DELETE/DROP/reset path for patch
staging/watermarks. Code generations change only in atomic successful preinstall
completion and installed-WAL receipt mirroring; these retain original terminal
audit/receipt in the same SQL transaction. Tests intentionally corrupt SQL solely
to exercise fail-closed custody, never as an exposed lifecycle feature.

## Exact-source gates (all terminal exit0)

Machine command/features/start/end/host/source/log-hash receipts are in
`adr0031-c2-custody/fixed-gates/status.json`; supervisor joined, no live build.

- FULL `cargo test --locked -j2 -p coglet-proto`: **188PASS/0FAIL/1ignored**,
  35 outer summaries, no filter. Existing crash_child helper is explicitly invoked
  by its crash tests; no new ignore.
- FULL runtime LIB default **173PASS**, native-engine serial **206PASS**, no failure,
  ignore or filter. These are LIB inventories, NOT runtime PACKAGE/workspace.
- Real encrypted `generation_lifetime_real_receiver_retains_cas_across_local_authority_renewal`:
  **1PASS EACH default/native**, 47/78 filtered; actual install42/stop/reopen/
  installed replay42 refusal/higher43/original SQL+WAL, no guest execution claim.
- `installed_push_crash_reconciles_exactly_once`: **1PASS EACH default/native**,
  47/78 filtered. Actual original wire QUEUED→owned SIGKILL→no WAL cut→corrupt
  required-table-view startup refused(status1)→restore EXACT saved table/rows→
  authenticated fresh daemon autonomously completes SAME ID once, original bytes,
  tree/gen and no duplicate-cut controls. No retransmission/second install.
- Strict affected alltarget Clippy default/native, fmt and diff checks: exit0.

Three new named tests cover eight live summary/audit/receipt corruption cases,
five missing/invalid schema cases on original-store reopen, and three lost-row
reopen/uint64MAX controls. In addition, the complete proto package retains actual
healthy initial/preinstall/failed/cancelled/installed/mirror-revocation/exhaustion
controls. Store tests use documented synthetic verifier/data-only Wasm; daemon
and wire tests are distinct real paths, native feature is not itself guest proof.

Independent separate-session **sa-0-c24d1acf APPROVE**, exact49d8ddd entire six-file
delta vs87b685be. Reviewer read callers and ran isolated SQLite SQL probes, no
Cargo; noted multi-target scan cost above. Architecture audit sa-0-7ffa8944 preceded
the implementation and is not acceptance approval. No whole-card review claim.

## Honest limits and retained failed development

This detects partial retained schema/history/summary loss or inconsistency, not
coordinated rollback/removal of ALL databases/WALs and external identity evidence.
Such deletion is not an explicit supported reprovision operation; it cannot be
labelled old-identity lifecycle acceptance. No reset API or anti-rollback contract
has been added. Invalid original signed artifact/private WAL validation remains
its existing distinct runtime gate, not replaced by SQL witness consistency.

Initial compile error (Result alias), original RED3, expanded corrupted-receipt
oracle failure and daemon fixture's first new startup refusal are retained raw.
The latter is expected stronger custody semantics, not an erased flaky retry:
fixture now asserts that refusal before exact table restoration and completion.
All production changes are the read-only custody guard; no scheduler/grant/clock/
receipt/signature/history mutation. Earlier B/C/D evidence remains by reference.

Original E and retained UNKNOWNs are still OPEN: parallel Linux enrollment reset,
pre-Session Apple connect timeout, Swift early native-enrollment cancellation,
full final-head PACKAGE/workspace/real paired architecture/CI/whole-card review/
merge queue/main ancestry. Passing serial C2 gates does not resolve those failures.

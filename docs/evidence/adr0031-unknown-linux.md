# Retained enrollment failures: separated boundaries and Linux fixture mitigation

Qualified test-only source `d513a724f52a39d73ab514a2c6564ffb950bc0f0`, parent
`ab9de60c3f70f5320dca60ab5d0c468d3aa14bb2`, hermes-worker-a3,
2026-11-29. PR235 DRAFT/no merge/deploy; no whole-card/CI clearance.

## Three distinct boundaries, not one invented root cause

1. Linux D2 raw `adr0031-d2-parallel-failure/runtime-default.log:314-321`:
   initial `hub.enroll` reset code1;166PASS/1FAIL. Canonical, alias and installed
   patch tests all used the SAME authenticated hub/device seeds61/62 although
   ports/SQL/WAL were different. The process-wide scheduler shares `(local,peer)`
   state, allows only two unclassified incoming streams, and drops/reset-code1
   the third before handler entry. This is a real independent-fixture collision
   hazard, but the original responder did not retain its reason; a raw code1
   alone cannot retrospectively prove which guard/error fired.
2. Apple raw `adr0031-ci-40653/ci40653-apple-runtime.log:1193-1212` and
   `adr0031-b4-0a6b737/apple-runtime.log:1181-1200`: timed-out unwraps at historical
   underlying `device.connect(hub.addr(), ALPN)`, BEFORE Session construction or
   enrollment. They were already serial and include the independently keyed tail
   fixture. Existing loopback-only repair7c8eb0f is relevant but its Linux
   advertisement invariant is NOT an Apple firewall reproduction/qualification.
3. Swift raw `adr0031-b4-0a6b737/macos.log:1896-1904`: native enrollment throws
   CancellationError after0.780s, not normal expiry of its30s watchdog. Mock stderr
   was discarded and callback-origin/Task cancellation evidence is absent. Keep
   UNKNOWN until actual native trace/proof; no justified production fix yet.

Parent independently read these raw failure markers. Additional read-only audit
by separate session sa-0-34866b57 is retained in `enrollment-diagnosis.md`; it is
reported diagnosis/source inventory, not execution or a final approval.

## Actual executed Linux mechanism and mitigation

New `shared_fixture_classifications_reset_third_enrollment_but_unique_identities_do_not`:
three independent authenticated encrypted Session pairs intentionally share their
endpoint identities. Hold two actual scheduler classification permits directly,
then third actual valid enrollment resets code1 with ZERO handler calls. Release
the original permits: retry the still-unhandled request on the SAME connection /
identity succeeds exactly once. This is not a newly established reconnect test.
A separate three-pair unique-identity control keeps both unrelated reservations
held while the third enrollment succeeds. Explicit permit ownership is a
scheduler-custody mechanism seam, NOT reproduction of historical natural timing.
No production hook, capacity change, sleep-based race or synthetic error reply.

Runtime canonical/alias/installed-patch fixtures now derive disjoint deterministic
hub/device keys from a scenario/role domain. Keys remain unchanged within a given
fixture's lifetime/reopen; target/coglet63/foreign64, grants, request contexts,
alias cutoff and security assertions are unchanged. Correlation-ID or UDP-port
changes alone could not isolate the scheduler; no serialization workaround added.

`manage_fixtures_have_disjoint_endpoint_identity_pairs` is used against the SAME
key helper as all three actual fixtures: genuine RED against their old seedvalues
was1pair instead of3, then GREEN after identity isolation. Original code1 failure
remains retained and is NOT relabelled historically caused/fixed by this probe.
The specific shared-fixture hazard is removed and deterministically guarded.

## Exact-source qualification

Machine commands/features/start/end/source/host/exits/log hashes:
`adr0031-unknown-linux/fixed-gates/status.json`. Serial supervisor joined exit0.

- FULLproto **189PASS/0FAIL/1ignored**,35 outer summaries,0filter; existing crash
  helper explicitly invoked by normal crash controls, no new ignore.
- FULLruntime LIB **174default/207native**,0failure/ignore/filter. Default uses
  normal parallel libtest; native full LIB is serial. Neither is PACKAGE/workspace.
- Actual affected three tests+identity guard **4PASS EACH default/native** with
  explicit `--test-threads=3`,170/203filtered. No repeated stress/stability claim.
- Explicit encrypted mechanism **1PASS**,73filtered; also included in FULLproto.
- Strict affected alltargetClippy default/native,fmt,diff: exit0.
- Separate independent exactd513 vsab9 scoped review **deleg_29ea09f2/task0 APPROVE**,
  read source and supplied logs, no Cargo. Corrected evidence boundary: successful
  retry uses existing connection, not new reconnect. Not whole-card approval.

## Real integration gate before further final-head CI

Fresh fetched main was `eb8a7a4ba4348548c90a603eaef25edfbf565aa4`, common ancestor
`64804bba2e2222955fdab085213419876902fc32`. Read-only
`git merge-tree --write-tree d513a724 origin/main` returned1 and conflicted tree
`34f962d4bc0b9487d6215cb6c2e792c1d88aa292`; raw output retained. FOUR actual conflicts:

- crates/coglet-cli/tests/operator.rs
- crates/coglet-hub/tests/operator_saga.rs
- crates/coglet-runtime/src/manage_control.rs
- crates/coglet-runtime/tests/device_lifecycle.rs

This is not speculative catch-up. Supported no-force-push real-conflict
integration must preserve ADR0031 migrations and main's new trace/shadow/memory
custody, then fresh changed-head gates/review. Read-only analysis sa-0-acfa10f4
reported additional auto-merge semantic hazards: receiver completed_trace checks
must recognize canonical and retained historical step methods; new TargetPin
trace_archive field requires literal updates; incoming native shadow tests still
use retired Git/management setup and need current patch helpers, not deletion.
These findings are NOT yet applied or validated. Existing child/dependency
ownership is unchanged; integration preserves landed main, not feature expansion.

GitHub readback had no new PR workflow run after old3c576; current source is NOT
CI qualified. Resolve actual conflicts before final hosted execution. Then keep
Apple pre-Session and Swift cancellation diagnosis distinct, followed by unfiltered
workspace/full default+native runtime PACKAGE/real paired transform artifacts,
common reference+mock, encrypted deploy+daemon proofs, strict full gates,
independent exact-FINAL-head whole-card review and required merge queue/main
ancestry. No new owner, grant, budget renewal, approval or acceptance waiver.

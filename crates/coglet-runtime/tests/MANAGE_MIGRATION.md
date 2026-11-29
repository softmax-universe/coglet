# Phase-B lifecycle coverage custody

Original source: PR235 `7ebc1a1`, `tests/device_lifecycle.rs` and
`tests/support/device_receiver.rs`. No test removal or green inventory claimed.
The conversion retains each original test name unless explicitly mapped here.
`Bundle` setup is replaced by deterministic signed manage patches, not seeded
installation. Install consumes the exact staged tree and receipts keep original IDs.

| Original coverage | Current-protocol replacement | Status |
|---|---|---|
| push/install/stopped/status/repeated install | same named tests; signed patch -> exact tree install; live_tree/generation | port in progress |
| wrong/expired/signature/generation delegation | same named cases and exact authority denial, original bytes | port in progress |
| enrollment expiry, exact method, generation, peer/actor/ticket/target | same named tests, manage.patch exact-method grants | port in progress |
| absent accepted artifact | same name: missing applied original patch custody | port in progress |
| retained artifact tamper/loss and installed vs staging | same named tests, actual patch audit tamper/loss, live tree unchanged | port in progress |
| expiry while waiting on service mutex, kill switch, native journal | same names with real current patch/install setup, existing WASM/native assertions | port in progress |
| initial install expiry and later revision | `first_install_expiry_leaves_no_code_identity_and_new_ref_retries_cleanly`: expired boundary creates NO WAL/private namespace, restarted/non-restarted controls, higher-generation root installs exact new code. Old test incorrectly opened the intentionally absent WAL (ENOENT); actual absence assertions are stronger, no production change | default+native1PASS EACH; remaining lifecycle migration open |
| lifecycle retries/receipt original scope/foreign scope/method collision | same names, retained WAL and SQL original receipt checks | port in progress |
| preinstall original queued ID / receipt / supersession / revoke / expiry / capacity | same cases must use patch admission/boundary, not retired validator | OPEN; no fake verifier or test skip |
| actual daemon SIGKILL original queued patch | same original IDs, actual process death required | OPEN phase C; old Git validator barrier is NOT patch proof |
| installed queued patch and WAL-first mirror recovery | same negative custody and actual new boundary; SQL names migrate only with real semantics | OPEN |
| receiver read/write/inbox/pause/step/detached/stop | all existing support/device_receiver names; patch/install setup only, assertions retained | port in progress |
| frozen code export/fetch | removed wire behavior; no invented tail equivalent | archived by earlier receiver conversion, not a current pass |

Proto accepted_refs (19 failing baseline) and git_session_iroh (2 retained
failures) remain present until their individual row mapping and replacement tests
exist. Git-only representation cases may retire only after authority, replay,
race, original-intent receipt, framing and recovery guarantees are accounted for.
CLI attach remains OPEN: ADR0018's closed local-1 operator catalog and result
union do not expose manage. Direct CLI runtime access is forbidden by the hub
spec. An independently reviewed ADR amendment must precede that new seam.

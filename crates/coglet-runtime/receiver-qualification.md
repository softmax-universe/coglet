# Runtime receiver qualification

## Current conversion boundary

The production control receiver now uses `manage.read/write/pause/step`,
`runtime.manage_step`, `ManageLimits` and `TargetPin.manage`. Reads, write CAS and
new audit hashes use the current ABI Git-tree identity. The library test
`production_manage_control_current_hash_scope_and_wal_reopen` exercises encrypted
iroh through the real receiver with locally seeded installed lifecycle state;
it is not install, patch activation, native-step or daemon-crash qualification.
Predecessor receiver requests/intents/receipts remain byte-identical on reopen;
previously queued old-name requests are refused without guest entry, and an
already unknown old attempt still requires original journal reconciliation.
The legacy qualification below describes the predecessor implementation, NOT
current router conformance. Its wire harness still needs complete conversion.

## Current wire harness subset (not full router conformance)

`python3 crates/coglet-runtime/run_receiver_conformance.py` now boots the
production receiver with a signed generation-1 `manage.patch`, exact
`hub.install`, current 2.0 enrollment and a real native step zero. No Git
subprocess, accepted-ref bundle, seeded installation or canned operation reply
is used. Local executable/provenance admission is not a qualified router H build.

The runner executes **21 unchanged frozen requests**, including old-name control
requests inside the accepted alias window. Wire evidence stays exact; durable
request/audit oracles require canonical names. Original retired WALs establish
baseline and final state. An independent Python Git-tree implementation checks
current snapshot/code identity and is tested against actual SHA-256 Git trees;
it does not read specification fixtures. Native policy, nonzero measured compute,
exact Wasm hash and `runtime.manage_step`/original ID are checked for every baseline.

The current run (`receiver-final.log`, evidence directory
`coglet-runtime-receiver-1mww06i1`) passed 21 cases with no skips and rejected
147 deliberate in-memory evidence corruptions. Input guard3/helper6/native
all-target strict Clippy/workspace all-target compilation also passed. Earlier
runs twice timed out on the first `pause-single-step` request; a diagnostic run
and later uninstrumented run passed. **Cause remains unknown**: no deadline,
clock or production code was relaxed. This is not stability qualification and
passing later does not erase those failures.

Four frozen Git-export cases are explicitly archived in `ARCHIVED_GIT_CASES`;
their inputs and historical snapshot self-consistency guard remain unchanged.
The current fixture no longer contains their raw transfer dispatch, observation
grant selector or quarantine polling, and the executable registry no longer
advertises them. `current_receiver_subset_excludes_archived_export_execution`
guards that structural retirement; it is not a wire or historical-replay proof.
They are not skipped current passes or a wire alias. Replacement tail authority,
shared patch conflict/replay/path/oversize fixtures against reference and mock,
canonical-only/new-protocol corpus, and full router conformance remain gaps.
The historical 25-case evidence below is not current acceptance.

## Filesystem patch install increment (not full conversion)

`production_patch_install_status_successor_reopen_and_start` in
`tests/manage_install_iroh.rs` drives the actual encrypted Session -> DeviceHandler
path: signed root patch at generation 5, no preinstall WAL/private service,
refused unknown tree/expired install scope/patch-ID collision, exact install,
separate original patch and install receipts, successor patch at generation 6,
and handler retirement/recovery. No seeded install or Git validator is used.

| Requirement | Named test / observation |
| --- | --- |
| Install consumes applied original patch custody under SQL writer, not a staging read | `authority::patches_tests::install_consumption_rederives_exact_original_patch_under_sql_writer`; actual encrypted production test above |
| Initial status reports staged tree's generation only after install | Production test: live_tree + generation 5 after install, 6 after successor |
| Current install authority, exact tree and cross-method IDs | Production test: expired ticket-scope install denies with no WAL; wrong tree and patch-ID collision deny; original install retry returns original receipt |
| Signed root/successor replay without Git | Production test retires handler, recovers same original WAL, retries original install and starts with current policy |
| Native guest after running recovery | Same test with `--features native-engine`: start, retire/recover running, pause and actual manage.step; committed journal has native engine policy, nonzero measured compute, exact executable hash and synthetic runtime.manage_step correlation; another retirement/reopen preserves that exact journal |

Default build asserts start refusal, not native execution. Native evidence is an
in-process handler/runtime/WAL restart, **not** a cogletd SIGKILL/subprocess proof,
not changed-Wasm execution, not authenticated router-build qualification, and not
full router conformance. The broader daemon tail/deploy/mock/CLI/Git removal and
whole-workspace qualification remain incomplete. Historical Git install roots
and mixed legacy-root/patch histories still need final conversion qualification.

## Durable logs and bounded tail increment (not full conversion)

| Requirement | Named test / observation |
| --- | --- |
| Canonical JSONL, full UTF-8 paths, invocation order and 32768-byte entry split | `tests/log_stream.rs`; real WAMR `native_log_stream_orders_stdio_files_and_host_output_by_invocation` interleaves stdout/stderr, a guest file and structured host output |
| Exact append bytes and prior prefix, empty files, durable modern-marker fence | `log_stream_forgery_tests`: same-length forgery rejected live/on reopen; empty create/reopen; missing marker/delta refused after activation |
| Capacity refusal before commit and no failed-step visibility | `capacity_refusal_is_a_recorded_abort_before_commit_and_never_drops_history`; failed-step and torn-WAL log stream tests |
| Unknown-attempt reconciliation with original ordered append custody | `recover_attempt_with_logs` regressions; record-only recovery refuses log growth without inventing order; original detached worker publishes explicit delta |
| Database prepared artifacts retain exact ordered delta through recovery | `crash_publish_takes_ordered_logs_from_exact_artifacts_not_ambient_staging`; forged prepared stream is refused against derived output |
| Bounded wire stream, cumulative credit, invalid cursor, highwater wait/timeout, FIN, actor and delegation revocation, all historical paths | `production_tail_wait_credit_cursor_chunks_paths_and_revocation` over encrypted iroh; seeded install/test Engine is explicit |
| Actual daemon root-patch install, real WASI logging, SIGKILL, stable cursor and later real Wasm without another start | Linux/native `production_daemon_patch_install_native_tail_sigkill_resume_and_later_wasm`: no seeded install; generation 5/root signed patch and original patch/install receipts; native journal has exact module hash, nonzero compute and stdout marker before and after restart |
| Current daemon/reference-router enrollment | `enrollment_selects_current_router_and_refused_offer_keeps_original_invite`; actual daemon test negotiates 2.0 through shared reference Kernel/MockHub |

The daemon test's supervisor removes **only its exact reaped child's stale adapter
socket**. It does not prove daemon-owned socket reclamation. Native executable
and provenance bytes pass local receiver policy, not a qualified router build/H
saga. Legacy log prefixes retain original custody without fabricating historical
append order; only new committed appends receive stream offsets. Modern frames
are strictly marked and verified thereafter. The retained stream is bounded at
256 MiB and never drops history; the WAL frame still embeds full file state and
therefore has a smaller effective per-step capacity. Rotation must preserve the
logical stream; no product rotation mechanism is qualified by these tests.

This increment does not qualify a queued patch's original-ID daemon crash
recovery, a changed-Wasm/tampered-artifact daemon cut, mixed legacy-install-root
plus patch-successor start, full reference/mock conformance, deploy/promotion,
CLI, deletion of Git control paths, or whole-workspace/CI acceptance.

## Historical evidence (predecessor implementation)

The runtime serves the frozen device-side `debug.read/write/pause/step`,
`hub.inbox/cancel`, scoped `hub.status`, immutable published `hub.git.fetch`, and
expired `hub.actions` admission through the production authenticated
`DeviceHandler`. The reference peer uses a device-dialed encrypted iroh session;
stdio only bridges bytes between the language-neutral harness and that session.
There are no fixture wire methods, canned replies, or reply-code rewrites.

`python3 crates/coglet-runtime/run_receiver_conformance.py` ran the 25 named cases
below successfully on the Linux native WAMR reference backend, with zero failures
or skips. This is this finite receiver subset, **not full hub conformance**.
`check_receiver_evidence.py` independently revalidated every original-WAL report
and rejected 100 deliberate in-memory evidence corruptions. Those mutation
controls and the five Python helper/custody tests are validator tests, not extra
wire cases. The runner prints the evidence directory and writes JUnit to
`target/hub-receiver-conformance.xml`.

ADR-0032 landed first as PR #162, merge
`d8725dcaf1479555a81af6c6bde89cb8cb8dc6c1`, after independent exact-head review and
required CI through the native merge queue. It changes only the foreign-receipt
case's expected error from `permission_denied` to `not_found`, with ADR/README
clarification. The receiver preserves nondisclosure: foreign and unknown IDs have
identical error objects. Both receipt and original-method grants are present in
the ownership control; no missing-grant bypass is used.

Final whole-workspace/native gates, independent receiver exact-head review,
required CI, receiver PR and native-queue landing remain separate release gates;
local frozen qualification alone does not claim they are complete.

## Frozen requirement-to-case matrix

Every default first completes actual native step zero and durably stops with an
empty router and inbox. Pause profiles then explicitly start; held profiles then
pause and enter a second actual bounded guest. Before the case, the receiver is
retired and its **original** WAL reopened for the baseline, then the same receiver
is reconstructed. After the case, the actual held guest is awaited, session
serving is aborted **and joined**, handler ownership retires, and the original
WAL is reopened again. Only exact lock-contention errors receive a bounded retry.
No still-owned WAL byte-copy fallback and no killed-guest completion inference.

| Frozen cases | Independent persistence / disclosure oracle |
| --- | --- |
| `action-expired` | Original request and negative accept retained; no new dispatch/order/outcome, journal entry, private effect or unrelated state change beyond the executed step-zero baseline. |
| `cross-owner-receipt`, `unknown-receipt` | Exact closed `not_found` error shape, no result/metadata; entire nonclock state and journal unchanged; foreign owner's original applied write, scope, receipt and bytes retained. |
| `debug-inbox-protected`, `debug-traversal`, `read-grant-is-not-write`, `write-stale-snapshot` | Correct path/grant/CAS refusal; committed files, staged boundary, operation IDs, receipts, queues, audit and journal unchanged. Read-only control actually reads its original file. |
| `read-actor-isolation`, `read-ended-ticket`, `read-missing-ticket`, `read-scoped-allowed` | Exact actor/ticket grant in allowed control, actual committed file text and independently recomputed ABI snapshot hash; negatives contain no private result and cause no state change. |
| `pause-single-step`, `single-step-requires-pause` | Actual counter guest commits step one once (`/data/count` changes `1` to `2`), original receipt/audit retained and paused state persists; unpaused refusal admits no operation or execution. |
| `status-actor-isolation`, `status-ended-ticket`, `status-missing-ticket`, `status-scoped-allowed` | Exact allowed scope and full stopped/step-zero/live-commit/pending projection; negatives disclose no status metadata and leave state unchanged. |
| `fetch-actor-isolation`, `fetch-ended-ticket`, `fetch-missing-ticket`, `fetch-scoped-allowed` | Exact granted immutable signed publication metadata; unauthorized scopes disclose none. Observer resets after metadata without credit; retired transfer quarantine entries return to their original baseline. No private live-tree export. |
| `inbox-durable-dedup`, `inbox-conflicting-id` | Exactly one full compact sorted-key ABI JSONL line, original event/sender/ID, index zero and escaped embedded newline; original applied receipt, one staged hub-origin boundary, one terminal audit and one wake. Conflicting retry cannot alter any of them. |
| `inbox-boundary-queued` | Real native execution overlaps queued admission and cancel; original operation becomes cancelled, cancellation's own ID/request/receipt survives reopen; no inbox append after actual guest completion. |
| `queue-backpressure` | 255 actual handler inbox admissions plus the held step; authenticated status observes 256 pending before readiness. Overflow consumes no operation/message/audit/boundary/line custody. After actual guest completion all admitted requests remain bound to receipts/pending state; any materialized lines have exact original provenance and contiguous indices. |

The setup guest returns at step zero and loops over native `memory.fill` at step
one. This keeps the bounded guest alive through queue setup without exhausting
the interpreter's maximum instruction allowance first. The pressure fixture has
an eight-second guest wall bound and delays readiness until 2.5 seconds after
entry, while retaining the case's unchanged two-second wire expectations and the
harness's separate ten-second teardown cap (the owned child driver uses a
nine-second deadline within that cap). Failure to observe a genuinely full,
still-running fixture fails setup. No timer or production budget is relaxed.

## Durable implementation and operational regressions

- Queue admission atomically retains original request/intent/scope, receipt and
  audit. Applied file/inbox bytes, wake, staged boundary and terminal receipt are
  one WAL frame; reads use the materialized staged snapshot, not initial files.
  `seal_boundary` is not used per mutation; the journal-derived base is preserved.
- Cancel reserves its own immutable operation ID. Message-ID dedupe compares the
  full persisted delivery without its runtime-assigned index. All receiver,
  lifecycle and Git operations share ID custody and pressure fencing.
- `detached.rs` reserves native execution, pins the original base/manifest/exact
  staged prefix, rechecks original authority at the same-WAL preguest fence, then
  releases SQL and coordinator locks around actual guest execution. The returned
  real observation reconciles into current state, preserving concurrent
  admissions/cancel; unknown outcomes remain fenced and are never blindly retried.
- Installed-push `code_pending`, artifact/restart validation and kill gates apply
  before every guest entry. Integration includes merged PR #152 `c46b214`.
- `hub.stop` fences new execution immediately but retains a queued original
  receipt while a detached guest owns an unresolved attempt. The same WAL frame
  that reconciles the real journal completes stop cancellation/receipt; unknown
  outcomes remain queued across reopen. The stop RPC waits without holding SQL
  or coordinator custody and reauthorizes each observation before acknowledging.
- The runtime-owned weak driver retries at 250ms, backs off transient errors to
  five seconds, and handles at most 16 operations per batch. It skips an already
  owned target instead of queuing another strong handler waiter. Queued inbox
  admissions do not spawn one drain task each. A terminal step returns before
  unrelated inbox materialization; the owned driver continues those batches.
  The blocking worker retains its permit if its awaiting task is cancelled.
- Original mutation authority/path checks remain distinct from an expired RPC
  reply allowance. Idle writes/inboxes return their actual applied receipt;
  in-progress mutations remain durable queued work, not bridge-transformed replies.

Named operational regressions (Rust suites, separate from frozen cases):
`back_channel_real_receiver_write_read_receipt_and_restart`,
`back_channel_real_receiver_scope_and_path_limits`,
`back_channel_real_receiver_inbox_dedup_reopened_wal_oracle`,
`back_channel_pause_is_durable_and_single_step_requires_pause`,
`real_bounded_guest_allows_durable_inbox_cancel_while_running`,
`ordinary_guest_completion_drives_deferred_inbox_without_another_request`,
`stop_waits_for_detached_guest_safe_boundary_and_receipt`,
`back_channel_single_step_runs_real_wasm_once_and_reuses_original_receipt`, and
`idle_durable_admission_outlives_rpc_timeout_without_terminal_failure`.
The last is an explicit trusted-clock fault seam, not frozen-wire qualification.

## Explicit exclusions

- Positive nonexpired `hub.actions` remains unadmitted (`unavailable`). The real
  expired-action rejection is not positive admission, adapter completion, or a
  complete action-outcome/recovery bridge. This card's acceptance names expiry
  only; no full bridge claim is made.
- ADR-0031's plain-filesystem / `manage.*` conversion is separately owned and is
  not implemented here. No new debug/Git control surface is added beyond this
  card's frozen methods. Factory DB/WASI work is untouched.
- Git-push cancellation is outside this card's withdrawn Git-receipt slice.
- This Linux reference proof is not Apple platform qualification.

## Reproduction

```sh
python3 crates/coglet-runtime/run_receiver_conformance.py
python3 -m unittest discover -s crates/coglet-runtime -p test_receiver_oracles.py -v
# Printed original evidence directory; validates reports, never regenerates replies:
python3 crates/coglet-runtime/check_receiver_evidence.py <evidence-directory>
```

Harness inputs are the frozen `conformance/hub/*.json` cases plus one
crate-owned file, `examples/support/receiver-fetch-logs-snapshot.json` (the
signed `refs/heads/logs` publication the fixture pins and the fetch oracle
compares against). It is a harness input, not a spec fixture: the harness reads
nothing under the spec tree. `tests/receiver_harness_inputs.rs` runs in the
required workspace test job and fails if any input is missing or unparsable,
if the case lists drift, or if a harness source starts reading the spec tree.

The runner owns every escaped implementation child by PID plus Linux start-time
identity in a fresh test-only evidence directory, and cleans it in a finalizer.
The pipe proxy's child has private pipes, not inherited harness stdout/stderr.
Teardown hooks spawn nothing: they await the real child result and exit, validate
reopened reports, fail the case on any missing/negative result, and kill only an
exact still-owned child on failure. This lets the harness clean its proxy process
group immediately after the final reply without killing the actual guest before
its bounded oracle completes. Raw reports contain only disposable fixture data.

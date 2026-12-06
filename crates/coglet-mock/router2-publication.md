# Protected deployment and publication-refusal composition lane

This opt-in lane drives the **same five** `conformance/hub2-publication` cases
against both the reference transport adapter and `coglet-mock::hub`: initial
deployment, source-tree substitution refusal, rewritten-output pin refusal,
authenticated rewrite failure, and native gate failure. It is not a replacement
for `run_router2_conformance.py`, and does not close any of that gate's remaining
original acceptance groups. In particular it does not qualify installed R3
promotion, paired-native replay, saturation fairness or crash/revocation atomicity.

## Current qualification status

The two new rewrite/gate-failure vectors are **RED reproducers**, not qualified
acceptance cases. Actual local-1 execution exposed a classification mismatch:
`build/process.rs::run` maps a nonzero authenticated child exit to `Error::Full`,
while `Kernel::saga_preflight_failure` deliberately retains `Error::Full` as
queued and `Service::run` retries it. Thus a completed rewrite/gate refusal does
not produce the terminal resource_exhausted receipt expected by these vectors.
Observed gate requests returned the real queued receipt after the unchanged
120-second request window, with repeated actual source-query/rewrite/gate
attempts, not a made-up terminal rejection. A separate acquisition exit 75
produced permission_denied before the intended operation's build progressed;
that is also a failing attempt, never qualification of the rewrite negative.

The original six-case lane's passing history is not a pass for this expanded
ten-case lane. The normative hub spec requires no staged/live change on rewrite
or gate failure but does not prescribe this local-1 terminal error code. The
producer owner must adjudicate whether deterministic tool failures need a
distinct terminal error classification or whether the fixture should instead
qualify queued/retry no-effect semantics. Do not change production merely to fit
an invented terminal contract, normalize the actual wire response, increase the
request deadline or silently treat acquisition failure as the intended refusal.
The original nine pending full-hub groups remain pending in either case.

## Real boundaries

The harness speaks diagnostic CBOR to a thin Python bridge. The bridge sends the
same values as length-prefixed JSON to the **actual trusted-local `local-1` Unix
operator socket**. It does not implement a builder, substitute IDs/targets, create
CI responses, import a detached artifact, or generate an expected reply. The
operator drives the receiving router's actual `Executor`/`Builder::new`/
`Profile::r3_wat`/`R3Config::load` path and the real encrypted Iroh target session.
This is a local-operator caller driving hub wire effects, not a new hub RPC.

Both backends use the same protected source, manifest, device, target, operation
ID and source-tree pin. Their fixture processes are isolated: they do not share a
process-wide transport scheduler. Existing dev-only installed-promotion tests
retain their distinct-device fixtures and their original deadlines/assertions.

The protected recipe uses the unchanged reviewed `tests/build/qualified-ci.json`
trust, native archive and engine-gate pins. It authenticates the actual successful
historical CI run and both native qualification archives. An installed `gh` path
may be supplied through the already-supported protected
`COGLET_R3_GITHUB_CLIENT` setting. No CI-run identity is invented for this local
execution and it never authenticates its own unfinished workflow aggregate.
The separately provisioned admission issuer is outside `/code`; no coglet private
key enters a build API. A new 5,000,000-us guest budget is selected **before**
source hashing/build/signing; existing native fixtures and wire deadlines are not
relaxed. The observable guest is shared unchanged with the existing R3 native
qualification fixture: payload-preserving copy/sign operations and NaN arithmetic
reach the real `log` import; the same admitted module traps after a staged log
at step two. Its source/manifest/output pins are selected before publication.

After the harness receives its exact terminal reply, `finish_on_eof` closes the
bridge input. The bridge requires the real Rust child to finish its independent
oracles and its exact named test to pass before it exits successfully. A late
oracle panic/nonzero/zero-test process cannot become a PASS. Readiness follows
real enrollment plus operator socket binding; no sleep substitutes for readiness.

The independent oracles reopen the receiving router Store and device SQLite:

- exact signed publication/delegation target and source/profile custody in that
  router's `kernel.db`, never another build fixture's Store;
- one matching `local.build.retain` audit record, authentic CI head/run/attempt,
  both exact archive hashes, and **every** digest-addressed public evidence blob;
- original and rewritten modules differ; provenance source/output/policy hashes
  bind actual retained bytes and the evidence manifest is independently rehashed;
- the saga's real status → patch → install → start → running-status children;
- exact retained signed patch bytes in the receiving device's original-ID SQL
  custody and an applied receipt, not merely an observer of the request envelope;
- independently prepared full code tree equals the receiver's installed files,
  exact rewritten executable and evidence manifest, and encrypted fresh status
  reports running at that revision;
- deleting the protected issuer and moving the source makes rebuilding
  impossible, while the same-ID terminal retry returns the identical response,
  artifact and sole retention audit without another patch.

That last control is a **cached terminal retry**, not daemon restart or uncertain
publication recovery. Existing separate installed lost-ack tests do not turn this
protected initial-deploy lane into protected installed-promotion qualification.

## Exact-artifact local native replay

The existing positive now also executes the exact protected rewritten module and
complete `/code` tree independently recovered from the receiving device's
installed patch basis. A fresh, explicitly local `RuntimeService` records two
committed steps and one trapping step, closing and reopening its WAL between
attempts. Literal expected hex payloads check copy/sign preservation and canonical
arithmetic; real `log` imports, full filesystem hashes and trap rollback must
match. `Runtime::replay` then reexecutes those actual records with native WAMR.
A changed host-call message on the rolled-back trapping record must fail replay,
even though that trap has the same input/output state hash.

Public `replay/` outputs retain setup, original local WAL, full journals, original
outcomes, record list and summary. After the real child passes, an independent
Python observer verifies record checksums/chains, literal host calls, exact signed
code and raw payload bytes, Git SHA-256 input/output snapshots, and every original
local-WAL frame/checksum/chain/journal plus its final files/cursor/empty queue.
Its explicitly synthetic mutation tests are parser controls only. No rewrite, imported/re-signed publication or
manufactured journal occurs in replay. This is local exact-artifact reexecution
on the executing architecture, **not the device's original WAL**, real wire wake
scheduling, authenticated trace acquisition, ARM paired replay or full original
`publish-rewrite-record-and-replay` acceptance. That group remains pending.

## Original device wire wakes and replay

After that separately labelled local control, the existing positive drives the
same test-local wire schedule through each backend's enrolled encrypted Session:
`manage.pause`, then three pairs of `hub.inbox` and `manage.step`. Each message,
operation ID, target, actor and trusted schedule seed is identical across backend
processes. These are real runtime inbox wakes, not synthetic Engine events or
new relay RPCs. The raw router sender is a trusted-local seam; it does not qualify
Kernel sender policy. The neutral harness still drives a single positive deployment
case; these post-EOF assertions add no acceptance identities and promote no
original pending group.

The original `DeviceHandler` processes the exact installed protected module.
Two turns commit real logs; the third traps after its host call. Its original
step receipt is correctly **failed/unavailable**, not fabricated as applied.
All three inbox deliveries remain applied. Real original-ID `hub.receipt`
queries and identical mutation retries must reconcile those exact terminal
receipts without appending one byte to the original device WAL, including the
trapping turn. The admitted wall budget and all existing fixture deadlines are
unchanged; only the four additional exact method grants/delegation entries are
provisioned for this protected fixture (dev installed fixtures are unchanged).

Public `device/` outputs retain a pre-wake original WAL prefix, the complete
quiescent original device WAL, literal request/reply/poll exchanges, original
journal records and actual native replay results. The observer parses every
frame/checksum/chain without opening a production recovery writer, reconstructs
each inbox append independently from the original message, binds each wake to
that append and original operation, verifies original receiver scope/receipt/audit
and both committed/trapping host calls, and independently recomputes Git
SHA-256 snapshots with the complete unchanged signed code tree. Native
`Runtime::replay` reexecutes the original device journals; a checksum-valid changed
trap call must specifically fail at native replay step two. In-memory corruption
controls operate on actual exported evidence, never manufactured executions.

The receiving enrolled encrypted Session now acquires each public ABI 0.1
record using the existing granted `manage.read @step/<n>` method, in bounded
16-KiB chunks. Local `ManageLimits` explicitly permits only `@step/0`, `@step/1`
and `@step/2`, independently of the exact method grant and signed delegation.
Before each record, the same link must refuse an ungranted foreign
actor with the exact canonical non-disclosing error; the authorized read then
succeeds. Every acquired byte must equal the corresponding original-WAL record,
including the trapped host-call observation. Native replay consumes these actual
acquired records, not a separately constructed journal. Every read/refusal must
leave the original WAL byte-identical; all device SQL tables must remain unchanged.
No extra trace RPC, invented signed export, rewriter or compiler is used.

The independent observer checks complete successful/failed receipts, retained
intent/scope, outer step results, trace binding, and every audit provenance field
against the original step and independently recomputed filesystem hashes. It also
checks immutable operations, terminal receipts, message custody, audit prefixes
and queued membership across every original WAL frame, not only the final state.
Controls on actual evidence must reach the intended semantic rejection: wake and
call controls invoke the exact shared semantic validator directly so a stale
checksum or duplicated-journal mismatch cannot mask a missing semantic assertion.
Separate intermediate-frame controls reject damage healed in the final snapshot.
Acquisition controls check disclosure, scope, offset, text, snapshot and EOF.
Synthetic parser unit fixtures are explicitly not native execution evidence.

This advances from local-artifact replay to actual device-wire/WAL composition
and enrolled-Session public record acquisition on the executing architecture.
It is not a standalone authenticated/signed trace archive, private/ABI 1.2 export
qualification, paired ARM execution, installed promotion, daemon crash recovery
or full original-group acceptance. No acceptance identities or pending-group
mappings change. No old Git/debug method is restored and no production/kernel
ownership changes.

## Substitution refusals

The two negative cases retain the positive case's original source, target,
request-tree, authority and protected acquisition pins. Source substitution adds
only a valid WAT comment after the request/profile hashes were computed; output
pin substitution changes only the configured expected rewritten digest to a
valid but different digest. Neither changes the incoming local-1 request. Both
use the real receiving `Builder::new` protected acquisition path. The source
case stops before rewrite; the output-pin case reaches actual rewrite and exact
output admission. The live bridge requires read-only Linux `strace` evidence
from the actual isolated operator process: source opens after readiness and
before the fixture reads the forwarded request, plus successful authenticated
transform source-check and rewrite children for the output-pin negative. A CI
acquisition failure cannot qualify merely by returning the same refusal code.
Only `openat`, `execve`, and `exit_group` are traced, with no read/write buffers or
environment values. Parser-unit traces are controls, not live evidence. Tracing
is required for every negative case; the positive native guest and its
deadlines are unchanged. These are admission controls, not a malicious transform tool,
post-signature substitution, richer journal/trap replay or installed promotion.

After the actual operator returns its complete canonical rejected receipt, the
independent oracle requires all device tables byte-for-byte logically unchanged,
no target patch/receipt callbacks, and every router table unchanged except the
three explicit rejected-operation tables. The oracle checks the exact original
canonical intent/digest/response, one empty saga, and exactly admission plus
rejected-finish audits. The admin sequence, build artifacts/evidence, registry,
authority, relay and dedupe are not exempted. Removing the source and protected
issuer then retrying must preserve the identical terminal rejection and complete
router/device snapshots. Only public assertion summaries and raw forwarding
logs are exported; no private keys or arbitrary database dumps.

These cases are bounded failure-before-publication proof. They do not promote
`publish-rewrite-substitution-rejected` or any other original acceptance group;
that inventory remains unchanged pending complete wire/oracle coverage.

## Actual rewrite and native gate failure

Two additional failure cases use legitimate independently pinned source trees,
not post-pin substitution or caller-supplied tools. The rewrite case adds a valid
core-Wasm start section to the observable guest; the qualified transform rejects
that unsupported section. It has no rewritten artifact (the summary explicitly
records null), and its configured output digest is merely syntactically valid.
The gate case changes only the guest's trap condition from step two to step zero.
Its actual rewritten output is independently computed and correctly pinned, so
output-pin mismatch cannot mask gate execution. The authenticated native gate
executes step zero and exits unsuccessfully.

The syscall oracle requires exact ordered authenticated child phases within the
actual operator request: successful transform source query, then exit-1 rewrite
with no gate for rewrite failure; successful source query and rewrite followed by
an exit-1 native gate for gate failure. Missing acquisition, an earlier failure,
a successful gate, absent exit, overlap or an extra tool invocation cannot pass.
The proposed vectors expect a nonretryable local-1 resource_exhausted terminal
receipt, but actual execution currently remains queued: see Current qualification
status. The bridge never changes that result. Parser controls exercise
missing/reordered/cross-masked phases.

All four negatives share the independently reopened all-table no-publication
oracle, exact immutable intent/terminal/audit checks, no target patch/receipt
callback and cached original-ID retry after deleting source/issuer. The complete
receiver WAL/quarantine filesystem (including directory entries) is compared
byte-for-byte before refusal and again after retry, in addition to all device SQL.
The authorized positive remains mandatory in the exact ten-case backend product.
These are initial-uninstalled refusal proofs, not preservation of an already-live
installed promotion, crash/revocation recovery or full original-group acceptance.
The original pending inventory is deliberately unchanged.

## Run

From the repository root on native Linux x86_64 with GitHub access to the pinned
public qualification artifacts:

```sh
export COGLET_R3_GITHUB_CLIENT="$(command -v gh)"
python3 crates/coglet-mock/run_router2_publication.py \
  --evidence-dir /absolute/fresh/publication-evidence
```

The runner builds the real transform tools and native test executable from the
current checkout, discovers that exact executable from Cargo's JSON messages,
and runs the unchanged language-neutral harness with `router2-publication.toml`.
It fails on missing credentials/artifacts, missing backend identities, duplicates,
SKIPs, failing cases or late oracle failures. It never falls back to dev evidence.
The output directory must be fresh. It retains raw builds/wire log, JUnit and both
real signed public publications with their public evidence blobs; private issuer,
router and coglet keys are not exported. Failure roots/logs are retained locally
and reported on stderr. Do not archive a failure's private issuer file.

The actual full hub gate remains the separate required acceptance inventory:

```sh
python3 crates/coglet-mock/run_router2_conformance.py
```

A green ten-case publication/refusal composition does not override that gate's
`INCOMPLETE` exit status or imply full-card approval, CI completion or merge.

# M1b.2 slice C: composed retention selector

This is a bounded synthetic component composition, not final native qualification
of acceptance clauses 5 or 7. The original gateway-only integration test is
unchanged. No dependency, lockfile, production API, wire, or deployment changes.

## Entry point and covered artifacts

`execution::receiver::tests::retention::secret_store_values_absent_from_retained_artifacts`
(in `crates/coglet-runtime/src/retention_tests.rs`) runs eight cases: success,
HTTP rejection, ambiguous HTTP error, HTTP timeout, reflected successful response,
AWS CLI error, AWS CLI timeout, and revoke after binding/before admission. Each
case closes/reopens both the real gateway database and runtime WAL and verifies
there is no provider resend or repeated receiver delivery.

The scripted Engine issues an actual committed `llm.complete` through the real
runtime host. The production gateway driver resolves a synthetic canary using an
executable fixture, calls a literal-loopback TCP pool, then uses the production
receiver coordinator's `receiver_admit`/`receiver_apply`. Confirmation reads the
exact canonical line from the receiver snapshot; the test does not allocate or
predict the inbox index. Terminal replies are consumed by a second runtime step
before export. No AWS network call, paid provider, private data, or deployment.

Every runtime snapshot file is decoded and scanned, including `/code`, `/data`
and `/logs`. All retained on-disk files are recursively inventoried and scanned,
including runtime WAL, SQLite database, live SQLite WAL and SHM, trace archives,
A reader holds SQLite WAL/SHM across reopen. Trace
archives are created by `RuntimeService::export_trace`, imported by
`Runtime::import_trace`, and their reconstructed files are scanned. Raw scans
also search the canary's hex encoding, because runtime file/blob content in
archives and WAL is encoded as hex.

ADR-0031 uses plain `/code` and deletes Git sync. The slice as first landed also
composed the `coglet_fs::GitStore` logs projection and scanned all Git objects;
the ADR-0031 core integration (PR #235) removed `GitStore` and every runtime Git
artifact, so that leg no longer exists and there are no Git objects to retain.

Every scanned byte stream has a same-shaped positive raw/hex detection probe
through the identical detector, on an in-memory copy (never corrupting SQLite
SHM). Natural public content controls must also be found in `/data`, `/logs`,
SQLite WAL and trace JSON. Required artifact classes
and SQLite sidecar paths are asserted present. Successful scans inventory zero
canary occurrences and assert empty action ledger, pending actions, dispatch
records and dispatch order; every guest-step journal also has zero actions.

## Validation

All Cargo commands used a private `CARGO_TARGET_DIR`, `CARGO_INCREMENTAL=0`,
`CARGO_PROFILE_DEV_DEBUG=0`, and `CARGO_PROFILE_TEST_DEBUG=0`.

- `cargo test --locked -j2 -p coglet-runtime --lib secret_store_values_absent_from_retained_artifacts -- --nocapture`:
  **1 passed, 0 failed, 0 ignored**; eight cases, live and reopened scans.
- `cargo test --locked -j2 -p coglet-llm -p coglet-mock`:
  **87 passed, 0 failed, 1 ignored**, including the unchanged gateway-only scan.
- `cargo clippy --locked -j2 -p coglet-llm --all-targets -- -D warnings`:
  **passed**.
- `cargo clippy --locked -j2 -p coglet-runtime --lib --tests -- -D warnings`:
  **passed**.
- `cargo test --locked -j2 -p coglet-runtime --lib`:
  **143 passed, 0 failed, 0 ignored**.
- `cargo fmt --check`: **passed**.

Mutation: temporarily added a scripted guest write of the synthetic canary to
`/data/mutation-leak.txt`. The same selector failed with exit 101 and
`secret retained: /data/mutation-leak.txt` (1 occurrence instead of 0). Restored
exact source bytes (`git diff --exit-code` passed), then reran the selector green.
The mutation was never committed. Evidence is retained in the implementer's
private workspace:

- `/tmp/hermes-work/c7908ec1-f8df-419e-864d-719d84cf5652/tmp/tmp.7x5x7WlIFA/mutation.diff`
- `/tmp/hermes-work/c7908ec1-f8df-419e-864d-719d84cf5652/tmp/tmp.7x5x7WlIFA/mutation-failing.log`
- sibling `composed-restored.log`, `gates-test.log`, `clippy.log`,
  `runtime-clippy.log`, and `runtime-lib.log`.

## Native process component

`native_shadow_aws_pool_retention_success_error_timeout_restart` in
`tests/support/shadow_aws_retention.rs` composes the actual `cogletd` child,
reviewed compiled Baby Bear guest, fake AWS executable and real loopback HTTP
pool in success, HTTP rejection and body-timeout modes. The fake pool verifies
that the canary appears in the authorization header, never the request body.
The driver uses the explicit `subscription-pool-only` fixture route. Gateway
and SIGKILL daemon restart preserve the original binding and do not repeat the
provider call or AWS lookup. Settled replies exercise the native trace publisher;
its decoded blobs are scanned, imported and independently replayed with a fresh
NativeEngine after the gateway/provider/pool are dropped. Timeout stays uncertain
and does not manufacture a terminal trace. All retained child files (including
SQLite sidecars while live, runtime WAL and daemon logs) and decoded committed
output files are scanned using per-stream positive raw/hex probes. Step actions
must remain empty. No Git repository exists in this runtime (ADR-0031).

This is additional native/process component coverage, not production authority
qualification: the parent `Link` still reads its fixture configuration, not current
serialized `llm.complete` grants/generations. It does not prove host gateway
embedding, rotating AWS values within one session, revoke-during-provider-I/O,
reflected-success/AWS-failure native modes or natural `/logs` content controls.
The stronger original acceptance remains open. The scripted selector's complete
artifact-class controls and additional modes are not retroactively native proof.

## Remaining qualification gaps

- Engine execution is scripted, not a compiled guest or actual `cogletd` child.
- Authorization/revocation is a host-policy fixture, not the authenticated device
  transport/current-grant-generation integration. Revoke coverage here is before
  admission, not a revoke racing a provider call.
- Git coverage was removed with the Git logs projection (ADR-0031); the
  validation counts above predate that integration and are not re-measured here.
- Trace archive bytes are real runtime exports written by the test, not the
  device's native trusted-local archive publisher.
- This test consumes terminal reply wakes before export. During implementation,
  exporting a still-staged unread reply and then reopening produced
  `recovered inbox wake binding/order mismatch`; that separate trailing-boundary
  scenario is not qualified or repaired by this slice.

These limits are intentional and must not be read as closing all original
acceptance requirements. Independent review, hosted CI, and normal landing are
still required; the PR remains draft.

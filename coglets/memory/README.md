# Journaled memory guest: trusted-local component v1

**Unauthenticated component, not a remotely callable service or authorization API.**
Only a trusted local runner may install seed bytes and append command inbox rows.
No guest label, actor/sender string, fixture identity, source generation, successful
query or committed write confers current permission. Do not install private data
or publish any output without the separate ADR-0048 runner/sole-Store boundary.

Uses the unmodified SDK and `sdk/memory` inverted index through path dependencies.
Standalone workspace; no root Cargo graph, frozen ABI/wire or index changes.
Manifest is ABI 1.0, with no capabilities, outputs or ordinary subscriptions.
There are no host imports for memory, SQL, network or Git and no authority RPC.
The compiled guest performs only restricted WASI file I/O; no timer, action, LLM
or log calls. No stdout/stderr or error-text logging. Propagated errors abort the
step; filesystem error strings are not serialized by this guest.

## Fixed private file contract

* `/code/memory/seed.json`: read-only, canonical **index version 1** snapshot from
  `Index::encode`, all records `origin: imported`. Only read before first state
  creation. Missing, noncanonical, local-origin or invalid seeds refuse. An empty
  canonical seed is allowed. A later code/seed replacement does not re-import or
  narrow historical state. New corpus import/migration is deliberately unsupported.
* `/data/inbox.jsonl`: ordinary ABI immutable host-appended canonical JSONL. Each
  `runtime.inbox` wake binds exact line index/ID and enclosed correlation/sender.
  Enclosed event kind is `memory.command`, with the payload below. Direct command
  events refuse. Sender strings are checked for envelope consistency, NOT auth.
* `/data/memory-state.json`: canonical guest-owned state version 1, containing
  `next_index`, the canonical index encoded as a JSON string, and `candidates`
  containing the **exact canonical candidate-file bytes** as a JSON string. This
  one-way binding is not self-referential and uses no new dependency. Both files
  must exist together; only both absent permits seed initialization. Old snapshots
  without the binding refuse; no implicit migration is provided.
* `/data/memory-candidates.json`: closed canonical version 1 object
  `{version,next_index,replies}`. Its cursor must equal the state's cursor. Each
  query reply has `inbox_id` and bounded `candidates: [{id,revision}]` only. No
  record text, score or total hit count. On **every wake**, including duplicates
  and manage-step, missing/corrupt/noncanonical/stale candidates or an impossible
  state cursor beyond the retained inbox row count refuse before writes. Closed
  nested schemas, reply/result counts, ID lengths/order and revisions are checked.
  This remains private **untrusted runner input**, never a permission or receipt.
  Newly processed batches replace output (empty replies on write-only batches).
  Healthy duplicate/manage wakes preserve the exact pair without republishing.

**Recovery limit:** if BOTH files disappear after prior commits, this component
cannot distinguish that snapshot from first initialization. It does not detect
whole-pair loss or consistent rollback/tampering. Detecting those cases requires
independent sole-Store runner custody; this component does not qualify it. Do not
infer authority or private-data safety from pair consistency or successful replay.

No command accepts a path, target, network address, repository or export request.
Only the two fixed guest-owned `/data` files are written; `/code`, inbox and
`/logs` are never written. Normal runtime transaction semantics are mandatory:
**any returned error discards both writes**, cursor, index and output. The guest
validates the complete bounded batch before issuing any write. Host failures
between writes still require runtime rollback; this is not standalone host-FS I/O.

## Runner-only command data

Versioned closed JSON objects; unknown fields, positional arrays, unsupported
versions/operations and invalid index data refuse rather than truncate:

```json
{"version":1,"command":{"op":"query","text":"blue moon","limit":8}}
```

```json
{"version":1,"command":{"op":"write","expected_revision":null,"record":{"id":"local-1","text":"synthetic blue moon","revision":1,"provenance":{"origin":"local","source_id":"synthetic-source","source_generation":1,"owner_principal":"synthetic-owner","scope":"synthetic-scope"}}}}
```

The runner, not a remote caller, supplies write provenance after authenticating
its administrator and retaining full target dependency custody. Creates require
revision 1 and null/absent expectation. Updates require exact previous revision,
strictly next revision, and identical provenance (including source generation).
Imported IDs never update, even if a write labels them local. Local records cannot
be relabeled. There is no delete, upstream write or owner-transfer operation.
Inbox index is the component's idempotency cursor; gaps refuse. This does NOT
replace durable runner correlation/content-digest receipt handling.

## Bounds / lookup semantics

Guest v1: batch 16 wakes, inbox 1,048,576 bytes, one canonical inbox row 16,384
bytes, seed 1,048,576 bytes, candidates 65,536 bytes, state at most
`2 * MAX_INDEX_BYTES + 2 * MAX_CANDIDATE_BYTES + 1024` bytes (including the
JSON-escaped exact candidate binding). Full reads allocate through
the host before the component checks length; the runtime's host-byte and memory
budgets must bound admission. The ordinary inbox cannot rotate: at the ceiling,
new work refuses; runner retention/migration is not implemented here.

The unmodified index v1 bounds apply: 2,048 records; ID/provenance fields 128 bytes;
text 2,048 bytes/record and 262,144 total; query 4,096 bytes/16 unique terms;
term 64 bytes/128 unique per record; 4,096 index terms; 16,384 postings;
1,048,576 canonical index bytes; 8 candidates/query; build work 278,528 and query
work 36,864 units. ASCII-alphanumeric terms, ASCII lowercase, AND intersection,
ascending opaque ID order, limit after intersection. Not SQL/FTS5, overlap scoring,
phrase search, stemming or relevance ranking. At most 16 replies of 8 candidates.

## Reproduction (from repository root)

Use a **private** target directory, never repository `target` or a shared target:

```sh
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
export CARGO_TARGET_DIR=/absolute/private/memory-guest-component-target
cargo +1.100.0 test --offline --locked --manifest-path coglets/memory/Cargo.toml --test guest
cargo +1.100.0 rustc --offline --locked --manifest-path coglets/memory/Cargo.toml \
  --target wasm32-wasip1 --release --lib -- -C link-arg=--max-memory=16777216
cargo +1.100.0 run --offline --locked --manifest-path coglets/memory/host/Cargo.toml \
  --example qualify_guest -- "$CARGO_TARGET_DIR/wasm32-wasip1/release/coglet_memory_guest.wasm"
export COGLET_MEMORY_WASM="$CARGO_TARGET_DIR/wasm32-wasip1/release/coglet_memory_guest.wasm"
cargo +1.100.0 test --offline --locked --manifest-path coglets/memory/host/Cargo.toml --test native -- --nocapture
```

The local `qualify_guest` wrapper invokes the **existing** SDK R3 transform source;
it is publication preprocessing, not an admission exemption. Build into a fresh
private target for reproducible pre-transform artifact hashes (Cargo can retain
externally transformed outputs). The host proof uses runtime `NativeEngine` WAMR,
not a mock or a Wasmtime-only guest host. It executes three real compiled steps
(local write, query after fresh instantiation, invalid query/abort) and independently
re-executes all three through `Runtime::replay`, checking filesystem hashes.

## Named acceptance / remaining gates

`tests/guest.rs` contains seven host-seam tests, originally all RED against an
empty `wake` before implementation. They cover fixed paths/candidates-only,
persistence/duplicate cursor, immutable provenance, validation-before-writes,
closed objects/version/path/wake refusal, injected host-write rollback and
repeatable native-code execution, and local-seed/corrupt-state rejection.

`host/tests/native.rs::compiled_memory_guest_journals_local_write_abort_and_independent_replay`
adds actual compiled WASI execution, nonzero metered compute, ordinary runtime
journal commit/abort semantics and independent compiled program replay.

Repair regressions: `tests/review_edges.rs` selected with `review_` contains ten
new/ported tests (seven included original tests are filtered out). The four
original failing review probes now require refusal. Additional cases exercise
healthy duplicates/manage initialization, closed candidate schemas, exact pair
binding, candidate size limits, cursor plausibility on manage-step, ordering and
batch limits. `host/tests/native_review.rs` adds
`compiled_memory_guest_refuses_incomplete_pairs_and_impossible_cursor_with_independent_replay`:
three ordinary compiled records plus six restored-snapshot manage records (one
healthy, five missing/corrupt/stale/cursor negatives), every record independently
re-executed through `Runtime::replay`. These are synthetic snapshot injections,
not an assertion that runtime atomic writes tear or a WAL crash/reopen proof.

**Not qualified:** authenticated runner/admin receiver; full Store dependency
unions/admission/publication/revocation; private exports/provider disclosure;
upstream sync; WAL crash/reopen or actual process restart; full conformance/CI;
private route, service deployment or installed bytes. The host fixture's build
provenance is synthetic scaffolding, not trusted build or administrator custody.
Those remain parent work; no full memory authority/privacy claim is made here.
## Opt-in coworld world-memory / skill-memory (FSF-2)

Required invariants: separately admitted local target and fixed coworld; current
runner authority before inbox admission/output reads; runtime rollback on error.
Scope, capability and verifier labels grant no permission. The private corpus
entrypoint and its runner are unchanged. Build `--features coworld` for this
alternative entrypoint; never replace an existing private-corpus installation.
Provision `/code/memory/coworld.json` as `{"coworld":"arena"}` on the new target.
Canonical `/data/coworld-memory.json` binds `next_index`, `memory` and private
`replies` in one write. Whole-file loss/consistent rollback needs runner custody.
ABI inbox bounds: 1 MiB, 16 wakes/batch, 64 KiB/row; gaps/unbound envelopes abort,
duplicates do not rerun. Bound command errors produce terminal `command_refused`
receipts without model mutation, so stale CAS cannot poison subsequent work.

Suggested mechanism: Fast Loop submits compact typed diffs from observations and
committed action receipts, never inferred action success. Example command payload:
```json
{"method":"memory.write","coworld":"arena","expected_revision":0,"write":{"kind":"world","diff":{"voxels":[{"at":{"x":0,"y":64,"z":0},"block":"stone"}],"ground":null,"clear_ground":false,"structures":[],"remove_structures":[],"containers":[],"remove_containers":[],"landmarks":[],"remove_landmarks":[]}}}
```
`memory.query` has `coworld` and `query`: `voxel` takes `at`; `world` takes pinned
`revision`, `offset`, `limit` (1..64), returns typed `records` and `next_offset`;
`skills` takes `intent`, current admitted `capabilities`, `k` (1..8). Pin revision
across pages. Replies carry inbox ID/revision, remain private, and never grant
provider disclosure. Overlarge replies yield `reply_too_large` (new ID, lower
limit/k), never truncation. Models: 1 MiB, 8192 cells, 128 entities of each type
and skills; writes 64 KiB, skills 48 KiB, reply batches 64 KiB. Null block is known
air; absent cell unknown. Named diffs upsert/remove explicitly; inventories replace.
Ground inference: modal top solid column height outside structure footprints,
>=3 columns, lower-y ties. This estimate is not proof terrain is safe. Known
structures take precedence over ground when classifying occupied voxels.
Skill writes are `{"kind":"skill","skill":...}`: closed types in
`src/coworld/skill.rs` retain primitive parameter schemas, gates, unique verifier/
run/artifact-digest pass/fail metadata. Retrieval filters ALL gates before lexical
overlap ranking, then pass count and ID. General entries replicate locally;
foreign-world entries refuse. Evidence is metadata, not signature verification.
Blueprints, palettes and acyclic recipe graphs are data; procedural entries hold
only digests. Executable installation remains Optimizer `manage.patch` + R3.
`coworld::cache::LocalCache` embeds in Fast Loop: hydrate authorized committed
Memory bytes outside dispatch; 64-cell read-through uses only the in-process
snapshot, never I/O/callbacks. Require latest committed revision on every read;
stale/unhydrated yields None/safe fallback. Refresh clears cells; failed refresh,
disconnect or revocation invalidates availability. Hydration is outside the
sub-50ms reflex budget. Tests print 8192-cell model lookup timing, not device SLA.
No live installation or authenticated world-memory service is claimed.

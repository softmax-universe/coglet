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
  `next_index` and the canonical index encoded as a JSON string. Cursor and index
  commit together. State restore validates version/canonical form/index bounds.
* `/data/memory-candidates.json`: version 1, `{version,replies}`. Each query reply
  has `inbox_id` and bounded `candidates: [{id,revision}]` only. No record text,
  score or total hit count. This is private **untrusted runner input**, not a
  caller response. The output is replaced on each newly processed batch, including
  an empty reply array on a write-only batch. Read only the latest committed
  output and correlate it to the committed input. Duplicate old wakes are no-ops
  and do not clear/re-publish old output. Manage-step may initialize an empty state.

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
bytes, seed 1,048,576 bytes, state 2,098,176 bytes. Full inbox reads allocate through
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

**Not qualified:** authenticated runner/admin receiver; full Store dependency
unions/admission/publication/revocation; private exports/provider disclosure;
upstream sync; WAL crash/reopen or actual process restart; full conformance/CI;
private route, service deployment or installed bytes. The host fixture's build
provenance is synthetic scaffolding, not trusted build or administrator custody.
Those remain parent work; no full memory authority/privacy claim is made here.

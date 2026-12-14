# Hub trace archive

`coglet-trace::Store` is the hub's local, synchronous durable storage component.
It accepts complete runtime-exported ABI 1.0/1.1 trace JSON bytes, not raw internal
runtime WAL files or independently appended journal fragments. No legacy code,
new wire method, network listener, or default remote debug grant is introduced.
A runtime/visualizer backend uses `query` to obtain archive IDs and `fetch` to
retrieve the exact replay bytes; runtime guest re-execution remains
`Runtime::replay` with an independently pinned engine/program.

## Contract

- `Store::open(path, Limits)` creates SQLite tables in WAL mode with synchronous
  FULL commits. Blob and discovery metadata commit in one IMMEDIATE transaction.
  Concurrent processes serialize quota admission. A persisted versioned quota
  policy must match on every reopen; changing policy requires an explicit offline
  operator migration. No automatic eviction, deletion, or overwrite exists.
- `ingest(run, observed_at, bytes)` validates the archive through
  `Runtime::import_trace`, recomputing blob/record/state integrity before commit.
  The returned ID is lowercase SHA-256 of **exact JSON bytes**, not normalized
  JSON or just final state. Whitespace-different archives have different IDs.
  Identical bytes deduplicate; identical discovery tuples are idempotent.
- The coglet index comes from the validated trace. Run ID is hub-assigned opaque
  ASCII `[A-Za-z0-9_.:-]{1,128}` metadata. `observed_at` is a nonnegative trusted
  Unix millisecond timestamp. It must not be taken from runtime logical time.
- Query supports optional exact coglet/run filters, inclusive observed-time bounds,
  an explicit bounded row count, and stable `(time,id,coglet,run)` ordering. A full
  page does not imply completeness; narrow the interval/filter for further results.
- Fetch validates the ID grammar, bounds allocation by stored byte length, checks
  the content digest and revalidates archive semantics before returning bytes.
  Missing, oversized or damaged content fails closed, never repairs silently.
- Default limits: 16 MiB/archive, 1 GiB unique archive payload, 100,000 discovery
  rows and 1,000 query results. These are logical payload/row limits, **not an
  exact filesystem-byte ceiling**: SQLite indexes, pages, WAL, transaction rollback
  space and archive-validation allocations add overhead. Deploy with a filesystem
  quota for a hard disk ceiling. Exhaustion returns an error and retains all
  prior accepted data. Each call is bounded by archive size but is blocking;
  network services must use bounded blocking execution, not the async reactor.

## Offline AI-call log

`Store::read_ai_log(archive_id, AiLogQuery)` projects retained `llm` host-call
attempts, including rejected attempts, from one explicitly selected archive. Use
`Store::query` for coglet/run/time discovery first. Authorize the complete archive
before either operation; a matching filter or possession of its hash is no grant.
This is not a live control, MCP, or remote export endpoint.

Rows have a one-based invocation sequence, coglet, step, call ordinal, result,
step status and a JSON-pointer request reference. A reply reference identifies an
inbox line only when a successful committed request has a retained reply. Private
request/reply bytes are never returned or searched. The frozen ABI does not type
reason/why, parsed plans, repairs, tool calls or per-call latency/spend, so those
fields are explicitly null, even if arbitrary input/output contains similar keys.
No generic decision calls are inferred from logs or actions.

Filters are ANDed: exact coglet, exclusive `after` sequence, and case-sensitive
literal substring over returned metadata JSON. Empty filters are rejected; pattern
length is at most 256 bytes. Limit is 1–100 and cannot exceed the persisted Store
query-row policy. `next_after` is the last returned sequence when another matching
row exists, otherwise null. Keep archive ID and filters fixed between pages.
Whole-archive fetch/integrity validation precedes filtering, bounded by the existing
Store archive-byte policy; no second index/database or provider call is introduced.

The archive implementation now lives in `coglet_runtime::trace` (the former
`coglet-trace` crate was folded into the runtime).
`cargo test --locked -p coglet-runtime --test ai_log` covers live recording/imported
replay equality, stable pagination, truthful missing fields, private payload
non-disclosure, literal matching, explicit archive selection and fail-closed bounds.
The broader live-control and dev-grant criteria in issue #383 remain deferred.

## Trust boundary

The supervisor must provision a private database directory and keep DB/WAL/SHM
files private. The library is a trusted local component, not an authorization
server: its caller authenticates the producer, binds it to the claimed coglet,
assigns run/time, and checks explicit per-coglet export grants before query/fetch.
Possession of an archive hash grants no authority. Archives include private inbox,
heard state and logs. Never expose this API directly as an unauthenticated route.
The frozen hub protocol has no trace-store method: a remote transport adapter needs
separate specification/authorization review, not an invented extension fallback.
Validation proves internal consistency, not producer signatures, completeness,
truth of observed guest output, or independent guest re-execution. Blob/cutoff and
provenance authentication remain the caller's responsibility.

## Executed tests

`cargo test -p coglet-trace`:

- `ingest_restart_query_fetch_independent_replay_has_identical_hash`: real runtime
  recording, SQLite close/reopen, filtered lookup, exact fetch, independent mock
  guest re-execution and equal output/final state hashes.
- `quotas_are_atomic_deduplicated_and_query_is_bounded`: exact-size acceptance,
  idempotence, row and input-size refusal, bounded queries and durable rollback.
- `corrupt_archive_and_corrupt_stored_bytes_fail_closed`: malformed JSON, changed
  final hash, unknown/invalid IDs and externally corrupted database blob refusal.
- `durable_policy_cannot_be_weakened_by_another_writer`: policy mismatch refusal.
- `concurrent_writers_share_the_total_byte_budget`: separate SQLite connections
  racing unique archives under one aggregate budget; only one can commit; negative
  coglet/run/time filters cannot leak matching rows.

These are component tests, not a new hub wire conformance claim.

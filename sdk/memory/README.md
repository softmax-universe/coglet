# Memory SDK

Two independent APIs are available:

- The root `Record`, `parse`, `encode`, and `query` API remains the pinned-consumer
  **token-overlap scorer**, unchanged. It is not full-text AND lookup and retains
  its historical clamping/truncation and two-byte-token behavior.
- `coglet_memory::index` implements the ADR-0048 version-1 bounded deterministic
  inverted term index. This is **component proof**, not compiled-guest/native
  qualification, private-memory authorization, or deployment qualification.

## Version-1 term profile

Terms are maximal runs of ASCII `[A-Za-z0-9]`, lowercased with ASCII rules. All
other bytes, including UTF-8 non-ASCII bytes, are separators. Single-byte terms
are included. Repeated terms collapse to one term. Query means **AND of all
unique terms**, with ascending opaque record-ID ordering (Rust string/UTF-8 byte
order, not numeric, natural, locale, or relevance order). The result limit is
applied after the AND. A nonempty query with no matching records succeeds with
an empty vector; an empty/term-free query is malformed. A zero result limit is
valid but does not bypass query validation.

There is no SQL, phrase, prefix, wildcard, stemming, OR, or ranking language.
Punctuation is only a separator, never an operator. Unsupported snapshot versions
and fields refuse. No input is silently truncated, scored, or clamped.

## Fixed limits

All sizes below are bytes, not Unicode characters. Every ceiling is inclusive.
The public constants in `src/index.rs` are the executable contract.

| Resource | Limit |
| --- | ---: |
| Snapshot/index version | 1 |
| Records | 2048 |
| Record ID | 128 bytes, nonempty opaque UTF-8 |
| Each source ID, owner principal, scope | 128 bytes, nonempty opaque UTF-8 |
| Source generation and record revision | nonzero `u64` |
| Text per record | 2048 bytes, nonempty |
| Total record text | 256 KiB |
| Query text | 4096 bytes |
| Term | 64 bytes |
| Unique terms per record | 128 |
| Unique terms per query | 16 |
| Unique terms in index | 4096 |
| Postings (unique record-term pairs) | 16384 |
| Canonical serialized index snapshot | 1 MiB, including JSON escapes/metadata |
| Returned candidates | 8 |
| Build work counter | `MAX_TOTAL_TEXT_BYTES + MAX_POSTINGS` |
| Query work counter | `MAX_QUERY_BYTES + 2 * MAX_POSTINGS` |

Build work charges one unit per scanned record-text byte and one per inserted
unique posting. Query work charges scanned query bytes, the initial posting-list
copy, and every subsequent two-list intersection comparison. Both counters use
checked addition and refuse over-limit work. A query's successive candidate lists
never grow, so the comparison bound follows from the sum of posting-list lengths.

These are deterministic **logical work bounds**, not CPU-instruction, allocator,
fuel, or wall-clock guarantees. In addition to counted term work, queries perform
at most 16 bounded-term BTree lookups and one walk over at most 2048 records for
candidate materialization. Build validates at most 2048 bounded records, performs
bounded BTree insertions and serializes at most 1 MiB; decode parses at most 1 MiB,
rebuilds, and compares canonical encoding. Transient parse/build/update copies are
bounded by these same limits; `write_local` may retain both old and new indexes
until success. The snapshot ceiling is not an exact resident-heap byte ceiling:
allocator/BTree overhead is platform-dependent. No host I/O, database, network,
clock, randomness or additional dependency is used.

## Snapshot and atomicity

`Index::build(INDEX_VERSION, records)` is the **trusted initial import/restore**
constructor. It accepts imported and local records, validates the whole corpus,
orders records by ID, and builds private sorted posting lists. Duplicate IDs
refuse, irrespective of provenance. Build consumes its input; an error produces
no index.

`encode` emits compact JSON in fixed struct-field order, with ID-ordered records:
`{"version":1,"records":[...]}` (no trailing LF). `decode` rejects oversized,
malformed, noncanonical, duplicate-field, unknown-field, and unsupported-version
input; posting lists are always rebuilt, never trusted from serialized input.
A bounded output writer refuses JSON escaping that would exceed the index byte
ceiling. The format is distinct from the legacy root JSONL corpus.

`write_local(record, expected_revision)` creates only local records with revision
1 and no expected revision; updates require the exact current revision and exactly
the next revision (overflow refuses). Origin, source ID/generation, owner and scope
are immutable. No local operation can overwrite an imported ID, relabel a local
record, mutate a source generation, or allocate an imported record. There is no
mutable-record accessor or delete API. Updates rebuild a complete replacement
before swapping, so malformed input, conflicts, and all global-limit refusals
leave the original records, provenance and postings unchanged. Persisting bytes
transactionally through ordinary guest `/data` is the embedding guest's job.

## Trust boundary and remaining obligations

The index returns **candidate IDs/revisions only**. Classification strings are
opaque labels from the embedding layer, not authentication or access grants.
`build`/`decode` do not authenticate snapshots: a trusted runner must verify source
bindings, exact text digests and revision custody before installation. In
particular a caller cannot be given `build`/`decode` as a local-write bypass.

The sole Store's immutable full record/digest provenance, administrator admission,
idempotent intent receipts, target-wide inherited dependency union, generations,
revocation, query and provider-disclosure checks, publication fences and durable
transaction/replay custody remain runner/guest integration obligations. Restoring
arbitrary JSON cannot confer authority. This crate does not claim to implement
those obligations, cross-process atomicity, compiled guest filesystem hashes,
read-only upstream synchronization, or the full ADR acceptance suite.

## Synthetic component verification

From repository root, with an owner-private `CARGO_TARGET_DIR`, debug info off and
incremental compilation off:

```sh
cargo +1.100.0 test --locked -p coglet-memory
cargo +1.100.0 clippy --locked -p coglet-memory --all-targets -- -D warnings
cargo +1.100.0 fmt --package coglet-memory -- --check
```

`tests/index.rs` covers AND/order/token semantics, deterministic snapshot rebuild,
malformed/version/size refusal, exact ceilings, global limits, immutable provenance,
revision conflicts/overflow, atomic failed updates and an independent synthetic
scan oracle. Root `tests/memory.rs` retains legacy-consumer regression coverage.
Only synthetic fixtures are used. No private corpus, raw logs, transcripts, or
brain-store reads are necessary or permitted for this component proof.

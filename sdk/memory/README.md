# Memory SDK

Independent, opt-in APIs are available:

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

## Bounded Sleep (`sleep`)

`Cut::new(step, target_dependencies, entries)` takes an owned, immutable snapshot
(oldest entry first). The trusted embedding runner must pin snapshot identity,
source bindings and the **entire target's historical readable dependency union**,
not just the selected entries. Unknown/unclassified entries refuse. Source ID,
source generation, owner principal and scope are preserved as distinct bindings;
these labels are not permission. No change is made to index-v1 storage or records.

`Sleep::run(&cut, requested, &asks)` does deterministic **extractive** consolidation:
newest-first exact-text deduplication, keeping complete records that fit, skipping
those that do not. This is not semantic model summarization. Include prior kept
entries in a new Cut if they should remain eligible; no hidden corpus is retained.
It returns kept records and an `Account` containing a smaller set of records and
at most three typed `ScopedAsk`s. `ReviewMemory`, `ReviewPolicy` and `LookWider`
map readily to the sibling optimizer's `Asker::Sleep` / `Deferred` requests, but
there is no dependency on that unmerged API. The caller supplies spend estimates,
scheduling/deduplication and Gate admission; no policy mutation API exists here.

Hard limits (metadata and JSON escaping count):

- Snapshot: 4 MiB serialized, 2,048 entries, 64 KiB text/entry, 256 distinct
  dependency bindings, each identifier nonempty and at most 128 UTF-8 bytes.
- Kept array: **2 MiB serialized**, including per-record dependency unions.
- Entire serialized Account: **12,000 Unicode scalar values**, including asks,
  provenance and JSON punctuation/escapes. Each ask brief is at most 600 chars,
  with a nonempty dedupe key of at most 128 bytes. Over-budget metadata refuses
  the whole run; it is never trimmed to fit by removing provenance.
- No run before **200** new steps; requested runs are allowed thereafter. At
  **20,000** new steps `due` is true even without a request. This is a pure
  scheduling decision, not a background thread or a guarantee callers invoke it.
  Regressing step numbers refuse. Failed runs leave the checkpoint unchanged.

**Privacy:** every kept/account record and every ask inherits the full Cut union
plus all prior successful Cuts' dependencies. Empty accounts, dropping text and
omitting entries cannot narrow that union. Equal text from different scopes may
merge only with the union attached, never into an untainted or single-scope result.
The trusted runner must independently retain this union in the existing sole
Store, including before admission, and reauthorize it at final publication and
provider dispatch. Creating a new `Sleep` is not declassification or restart
custody. This API has no Deserialize-based restore or authenticated exporter;
its serialized outputs are local component data, not a frozen wire contract.

`tests/sleep.rs` names the hard-budget/spacing, cross-scope negative, inherited
union/ask, metadata-overflow atomicity, generation/owner, deterministic ordering,
multibyte/escaping and invalid-snapshot cases.

## Context decay (`context`)

Additive helpers only: existing fast-loop APIs, serialized State bytes and the
memory guest are unchanged. Embedders must opt in; these are not active runtime
prompt or policy-installation limits.

- `BoundedText::new(StaticSummary, text)`: at most **6,000 chars / 16 KiB**.
- `BoundedText::new(CompiledPolicy, text)`: at most **60,000 chars / 192 KiB**;
  admission only, no compilation or installation.
- `EphemeralLines`: **256 lines / 12,000 chars / 32 KiB** total live text.
  Over-limit additions refuse atomically, without evicting live lines.
- Inject monotonically increasing **logical milliseconds**, never wall time.
  Prompt views exclude lines at age **>=1 hour**; Factory views exclude lines at
  age **>=3 hours**. Successful pushes/views physically prune 3-hour-old lines.
  No timestamp addition is used, so near-`u64::MAX` times do not overflow.
- Initialize with the full target dependency union, widen before admitting new
  sources via `add_dependencies`, and never infer authority from it. All views,
  even empty expired ones, retain that union: TTL is not declassification.

`tests/context.rs` covers exact TTL boundaries, byte/char/count refusal, atomic
admission, monotonic-time refusal and overflow-safe time comparisons.

## Outcome-weighted influence (`influence`)

Opt-in MemCryst component (docs/ideas/minimal-invoke-harness-and-memcryst-skill-coevolution.md).
`influence::Ledger` is a separate bounded state next to an `index::Index`; record text,
provenance and revisions are never read for mutation, and nothing in the guest wire,
`recall.rs` or the DISCERN belief ledger changes. It is a library API only: no runtime
default, no new authority.

- `Ledger::recall(index, episode, query, limit)` runs `Index::query`, orders the candidates
  by weight (descending, then opaque ID ascending) and binds the exact served
  `(id, revision)` pairs to the caller-numbered episode. `serve` does the same for
  candidates the caller already filtered for authorization; `rank` ranks without binding.
- `record_outcome(episode, id, revision, score_permille)` folds a score in `-1000..=1000`.
  Unknown, evicted, unserved, wrong-revision and stale-revision feedback refuse; the same
  score again is `Feedback::Duplicate` (no change); a different score refuses.
- Weight is `1_000_000 * sum / (1000 * (count + 4))`: fixed-point, damped by 4 prior
  zero-score outcomes, strictly inside `(-1e6, 1e6)`. A new record revision restarts at 0.
- `rerank_hits` composes weights with real `recall::Hit`s (`boosted_score` scales the score
  to 50%..150%); text and `chance_ppm` are copied unchanged, no hit is added or dropped.
- Bounds: 2048 records, 256 retained episodes (FIFO eviction), 8 records per episode,
  1 MiB canonical JSON. Only at the record bound, never-scored records no retained episode
  references are pruned; scored records are kept (a full ledger of scored records refuses). Episode numbers strictly increase, so an evicted episode can never
  be served again or take feedback: eviction cannot allow a replayed double count. Every
  mutation builds a replacement and swaps only after bounds pass.
- `encode`/`decode` are canonical (decode refuses anything that does not re-encode
  identically); `digest` is FNV-1a over those bytes for replay equality.

Not included: Router `invoke`, policy compilation, automatic scoring of outcomes, hub
persistence or any runtime wiring.

Test: `cargo test --locked -p coglet-memory --test influence`.

## Logarithmic temporal compression (`TemporalTimeline`)

Generic, domain-agnostic episodic memory that stays `O(log T)` instead of a flat ring
buffer. Events are opaque text; time is injected logical milliseconds. Additive: no ABI,
fast-loop or guest change. Types live in `temporal` (re-exported from `diary`), consolidation policy in `sleep`, the
renderer in `context`; `temporal-compression.mjs` is the JS/Node mirror.

| Tier | Holds | Default cap | Created when |
| --- | --- | --- | --- |
| L0 | verbatim events | `hot_limit` 20 | every append |
| L1 | immutable episode summary -> L0 child IDs | `l1_limit` 8 | L0 > `hot_limit`: oldest `rollup_chunk` (10) events, or up to a `boundary` (completed goal) |
| L2 | immutable chapter digest -> L1 child IDs | `l2_limit` 8 | L1 > `l1_limit`: oldest `l2_fanin` (4) episodes |
| L2 depth>=2 | digest of digests (the "L3" chapters) | counted in `l2_limit` | L2 > `l2_limit`: oldest `l2_fanin` digests fold and the result becomes the oldest chapter |
| Facts (L3) | durable fact / preference / landmark, exact text | `max_facts` 64 | fact hook, on every L0 -> L1 promotion |

- Live prompt-visible items are bounded by the config, so rendered size grows with the
  number of fold *levels* (`log T`), not with events seen. Folded and evicted items move to
  archives and are never deleted.
- `Hooks { summarizer, facts }` are injected. A summarizer that errors, times out (the host
  maps that to `Err`) or returns blank falls back to `fallback_summary`, so consolidation
  cannot fail and the no-summarizer path is fully deterministic. Replies are capped at
  `max_summary_chars`. The fact hook sees the exact events being archived; a fact too long
  to store whole is dropped rather than truncated.
- `events_for(id)` drills any L1/L2 summary (live or folded) down to its exact original L0
  events; `query_events(range, keyword)` searches live + archived events.
- `render_timeline` renders `[L2 chapters] -> [L1 episodes] -> [facts] -> [L0 hot window]`
  as `{prefix, facts, hot}`. Headers carry no counters. An append that triggers no rollup
  leaves `prefix` and `facts` byte-identical (prompt-cache hit); an L0 -> L1 rollup only
  *extends* `prefix`; only an L1 -> L2 (or deeper) fold rewrites it, once per `l2_fanin`
  episodes.
- `to_json` / `from_json` persist every tier, link and archive canonically and reject
  dangling links, bad accounting or tier overflow. The JS `serialize()` output is
  byte-identical to Rust for the same feed (`tests/fixtures/temporal-700.json`).

Tests: `tests/temporal.rs` (Rust, 13 cases), `temporal-compression.test.mjs` (`node --test`,
13 cases), and `tests/temporal_js.rs`, which runs the JS suite under `cargo test`.

## Inbox remains append-only

No runtime inbox, ABI or spec changes are included. ABI 1.0 explicitly
forbids truncation/rotation; current consumers pin `index` to line position and
persist their own cursors. Removing a prefix either leaves invalid indices or
rebases lines/wakes behind the guest's cursor. A host-only opt-in cannot repair
arbitrary guest-owned cursor bytes or alter these semantics transparently.
The fast-loop uses bounded range reads and an atomic byte/index checkpoint,
removing its lifetime 1 MiB read ceiling. The memory guest scans bounded rows and
retains only the wake batch, preserving its existing cursor-plausibility checks.
Both have >1 MiB cumulative-throughput tests; neither physically compacts bytes. The runtime receiver
itself appends without a dedicated 1 MiB inbox-size check (ordinary snapshot,
transport and host budgets still apply); the documented 1 MiB cliff is in these
consumers. A future reviewed ABI migration must address acknowledgment, base
cursor, durable wake/ID custody, archives and replay before enabling compaction.

## Native background Sleep runner

`background::BackgroundSleep` executes `Sleep::run` on one named native worker
(not in Wasm). Submit an owned immutable `Cut`; admission is single-flight with
no growing queue. `finish` polls without waiting and commits the baseline only
when the embedding's publication callback succeeds. Refusal retains the exact
result for retry. `Sleep::restore` requires the full trusted historical dependency
union, never just the currently kept records. Worker shutdown closes and joins.
The existing byte/character/ask/step budgets apply unchanged.

`coglets/memory/src/sleep.rs::SleepRunner` is the native step-loop integration:
it polls completed consolidation, prunes ephemeral context, widens the Cut with
all historical context sources, and schedules a due snapshot. Call it after
committed trace/memory steps, including idle steps. No thread reads live mutable
trace/corpus state. The embedding supplies the already pinned Cut and retains
sole-Store custody; the publication callback must reauthorize the complete union
and atomically persist output/checkpoint. This local runner does not install
policy, dispatch asks, export to providers, or introduce an authority bypass.

Tests: `tests/background.rs` exercises actual worker execution, bounded single
flight, all output budgets, publication refusal, restart taint and shutdown;
`coglets/memory/tests/sleep.rs` drives the step-loop and expired context pruning.

## Authority descriptors, write-before-read barrier, attribution gate

`coglet_memory::authority` and `coglet_memory::barrier` are in-process component
proof (no wire/ABI, no host I/O); the embedding owner serializes access.

- `authority::derive` gives a summary the MINIMUM authority of its sources (an
  `Evidence` + `Policy` summary is `Evidence`; a higher request is refused) and the
  INTERSECTION of the sources' audiences. A deriver outside any source's audience is
  refused, never silently dropping that source.
- `barrier::Store` assigns each write a global sequence at `stage` and makes it
  visible at `publish`; `head` advances only over a contiguous published prefix. A
  read pinned to `S` returns `Behind` until every write `<= S` is visible, so a
  reader never sees pre-barrier state. `abandon` releases a stalled sequence.
- A read by a non-owner without a `sharing` entry returns `Denied`, identical to an
  absent entity, and never falls back to an older readable version.
- `barrier::attribute` promotes a learning change only if it beats baseline by a
  margin and the sham, blocked-persistence, restart and rollback controls do not.



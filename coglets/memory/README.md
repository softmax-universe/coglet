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

Guest v1: batch 16 wakes, lifetime inbox read with bounded 64 KiB ranges,
one canonical inbox row 16,384
bytes, seed 1,048,576 bytes, candidates 65,536 bytes, state at most
`2 * MAX_INDEX_BYTES + 2 * MAX_CANDIDATE_BYTES + 1024` bytes (including the
JSON-escaped exact candidate binding). Full reads allocate through
the host before the component checks length; the runtime's host-byte and memory
budgets must bound admission. The inbox scan retains only this batch’s named rows,
not lifetime history. The ordinary inbox cannot rotate; storage remains append-only.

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
cargo +1.100.0 run --offline --locked --manifest-path coglets/memory/runner/Cargo.toml \
  --example qualify_guest -- "$CARGO_TARGET_DIR/wasm32-wasip1/release/coglet_memory_guest.wasm"
export COGLET_MEMORY_WASM="$CARGO_TARGET_DIR/wasm32-wasip1/release/coglet_memory_guest.wasm"
cargo +1.100.0 test --offline --locked --manifest-path coglets/memory/runner/Cargo.toml --test native -- --nocapture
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

Required invariants: a separately admitted local target with fixed coworld; current runner authority before inbox admission/output reads; rollback on step errors. Scope, capability and verifier labels grant no permission. The ADR-0048 private-corpus entrypoint/runner remain unchanged: never replace a private-corpus installation with this alternative (`--features coworld`). Provision `/code/memory/coworld.json` as `{"coworld":"arena"}`.
Canonical `/data/coworld-memory.json` atomically binds `next_index`, `memory`, private `replies`. Whole-file loss/consistent rollback needs runner custody. Inbox limits: 1 MiB, 16 wakes/batch, 64 KiB/row. Gaps/unbound envelopes abort; duplicates do not rerun. Bound command errors terminalize as `command_refused` without model mutation, preventing stale-CAS inbox poisoning.

Suggested mechanism: Fast Loop submits typed diffs from observations and committed action receipts, never inferred action success. Example payload:
```json
{"method":"memory.write","coworld":"arena","expected_revision":0,"write":{"kind":"world","diff":{"voxels":[{"at":{"x":0,"y":64,"z":0},"block":"stone"}],"ground":null,"clear_ground":false,"structures":[],"remove_structures":[],"containers":[],"remove_containers":[],"landmarks":[],"remove_landmarks":[]}}}
```
`memory.query` takes `coworld` and `query`: `voxel` takes `at`; `world` takes pinned `revision`, `offset`, `limit` (1..64), returning typed `records`/`next_offset`; `skills` takes `intent`, currently admitted `capabilities`, `k` (1..8). Pin revision across pages. Private replies carry inbox ID/revision, never provider disclosure authority. Overlarge query replies return `reply_too_large` (retry new ID, lower limit/k), never truncation; fixed write/refusal receipts are reserved separately.
Limits: 1 MiB model, 8192 cells, 128 entities/type and skills; 64 KiB writes/reply batches, 48 KiB skills. Null block means known air, absent means unknown. Named diffs explicitly upsert/remove; inventories replace. Ground inference chooses modal top solid column height outside structure footprints, >=3 columns, lower-y ties; not terrain-safety proof. Structures take classification precedence.
Skill writes: `{"kind":"skill","skill":...}`; closed types in `src/coworld/skill.rs` retain primitive parameter schemas, gates, unique verifier/run/artifact-digest pass/fail metadata. Retrieval filters ALL gates before lexical overlap, pass count, ID ranking. General entries replicate locally; foreign-world entries refuse. Evidence is metadata, not signature verification. Blueprints, palettes, acyclic recipe graphs are data; procedural entries hold digests only. Executable installation remains Optimizer `manage.patch` + R3.
### Advisory ownership and bounded undo

Required invariant: coworld Memory is the only persistence boundary; ownership
labels are caller observations, never grants or default edit refusals. Existing
`agent_block` writes and overlays retain their receipt-checked behavior. New
`record_ownership` writes take `regions` (1..64 `OwnedRegion` deltas), each with
`owner`, inclusive `bounds: {min,max}`, and up to eight `materials: [{item,count}]`.
Single-cell bounds represent player deltas. Same-owner boxes whose coordinate
intervals are at most two apart on every axis coalesce to a bounding box, including
bridge boxes. Sorted spatial unions and count/name tie-breaking are deterministic
within a batch. Counts saturate at u32 max and retain the top eight materials after
coalescing; they are additive reported counts, not a census (overlaps and repeats
can double-count, and previously pruned materials cannot be recovered).
File storage retains at most 128 regions; overflow refuses atomically, without eviction.

`owner_summary` queries take `bounds` and return `{advisory:true,regions,omitted}`.
Only intersecting boxes are selected; material counts describe the whole selected
box, not its clipped intersection. A deterministic prefix stays below 4 KiB,
with an explicit omitted count. Empty/default ownership never blocks world edits.

Suggested mechanism: write `scoped_world` with `scope_id` and `voxels` to capture
an atomic before-image while updating voxel observations. Repeated writes for a
retained scope preserve its first before-image, extend its cell set, and refresh
its position in the last-eight-scope ring. With file storage each snapshot is at most 96 cells and
16 KiB. Oversize builds return `value.error: "too_large_for_undo"` without a model
revision change in file mode. Query
`undo_snapshot` with `scope_id` to retrieve that before-image. Unknown cells are
`before:null`; known air is a Voxel with `block:null`. `undo` writes with `scope_id`
restore Memory observations only, never actuate the world. Later voxel writes
from another scope or ordinary/verified world updates invalidate intersecting
snapshots so undo cannot silently overwrite intervening observations. Evicted,
invalidated or consumed scopes are unavailable. File storage uses the existing
canonical Memory snapshot, with empty new fields omitted to preserve old WALs.

### SQLite storage for the trusted coworld guest

Build with `--features coworld,database` for WASI. Provision a fresh owner
database with `database_catalog.rs` and pin the schema, catalog digest, code
and `db.read` / `db.write` grants in an authenticated ABI 1.1 `DatabaseStep`.
Use the same coworld config, inbox and command types. The guest refuses to
initialize over an existing file snapshot. There is no automatic migration.
Plain `--features coworld` continues to use the file snapshot.

SQLite commits the inbox position, revision, private replies and model changes
together. The directory gives the number of index pages. The index tracks
core state (including replies), voxel and undo pages and ownership extents.
Each point lookup fits a single DB reply. Only changed pages are written.
The file byte, region and undo cell limits do not apply to SQLite. The eight
scope retention policy, per-command validation and reply budgets still apply.
Use revision-pinned world pages and bounded ownership summaries. A large
`undo_snapshot` may return `reply_too_large` while the corresponding `undo`
write remains available. A wake whose working set exceeds 32 statements or
the guest execution budget aborts atomically. In particular, broad spatial
queries and edits spanning many pages can exceed those budgets.

`python3 coglets/memory/check.py --out ABS_NEW_DIRECTORY` builds both variants
and runs the compiled guest against WAMR, SQLite and the runtime WAL.

### Transactional coworld beliefs (opt-in SDK ledger)

The trusted-local coworld guest accepts a `memory.write` with the existing
`coworld` and `expected_revision`, and `write: {"kind":"beliefs","batch":...}`.
The batch is the SDK `coglet_memory::belief::Batch` (observations, explicit edges,
and caller-supplied cash-out results), not the separate private-corpus ledger
below. See [the SDK contract](../../sdk/memory/BELIEF.md) for semantics and bounds.
No provider/sensor/check code is executed; supplied source and verification labels
are data, not authenticated truth or grants.

`memory.query` supports `{"kind":"belief","entity":"device:7","predicate":"location","at":2}`
and `{"kind":"belief_density","at":2}`. Entity identity and logical time are
caller supplied. Resolution returns `{kind:"belief",observations:[...]}` retaining
all agreeing sources, or `{kind:"abstain",reason:...}` with `identity_required`,
`no_evidence`, or `conflict` (and sorted `ids`). Recency alone never selects a
winner. Density returns exact integer `{conflicting,active}` counts.

The SDK history is stored in optional `memory.beliefs` in the existing private
coworld checkpoint; unused legacy snapshots reencode identically. Successful
batches commit once with Memory revision/CAS and the existing inbox cursor;
failed validation or cash-out leaves Memory bytes/revision unchanged while a
bound command still receives its terminal refusal and advances the inbox.
Duplicate wakes do not reapply. SDK reload replays and validates every batch.
The existing 64 KiB write, 1 MiB Memory and aggregate reply bounds still apply;
large query results refuse with `reply_too_large`, never truncate. No new file,
Hub endpoint, frozen ABI, installation, disclosure authority, or default private
corpus behavior is added. Tests: `cargo test --locked --manifest-path
coglets/memory/Cargo.toml --test coworld_beliefs` (public host seam, not live WAMR
or deployment qualification).

### Declarative skill bundles (bounded HyperSkill slice)

The same trusted-local `memory.command` inbox accepts CAS writes
`{"kind":"bundle","bundle":...}` and
`{"kind":"skill_profile","profile":{"skill_id":"roof","scope_profile":...}}`.
A bundle has `id`, ordered unique `members` (existing skill IDs, not bundles),
`preconditions`, descriptive `postconditions`, and `scope_profile`.
A profile has `adapter_kinds`, `required_capabilities`, `domain_tags`, and
`negative_exclusions` arrays. The optional snapshot collections `bundles` and
`skill_profiles` are default-empty and omitted when empty; old snapshots retain
exact encoding. Profiles are keyed separately so old Skill records and the
existing capability-only `skills` query do not change.

Query `{"kind":"bundle","id":"house","context":{"adapter_kind":"minecraft","capabilities":["mc.place"],"domain_tags":["building"],"preconditions":["stocked"]}}`
returns `{bundle,skills}` with skills in member order, or `command_refused` with
no partial result. Empty adapter lists allow any adapter; otherwise one must
match. All declared domain, capability and precondition labels must be present.
Negative exclusions match the current adapter kind or any domain tag and win
against positive matches. Bundle and every member's profile/gates are checked;
any set-aside member refuses the entire bundle. Profiles absent on legacy skills
are unrestricted beyond their existing scope and capability gates. A later skill
or profile replacement is checked on the next query, not cached as eligibility.
Postconditions are never injected into current facts or used to execute a chain.

Bounds: 64 bundles, 8 members/bundle, 128 member profiles, 32 unique labels/list,
128 bytes/label, 48 KiB per resolved bundle (including member data), within the
existing 64 KiB write and 1 MiB snapshot ceilings. Complete snapshot validation
checks this aggregate even on later referenced-skill replacements, so an admitted
bundle fits a single fresh inbox query. Multi-query batches still share the
existing reply budget and may return `reply_too_large`.
Validation and CAS failures leave encoded Memory bytes and revision unchanged;
the inbox cursor/reply still advances with a terminal refusal.

Exact limitation: this is only the opt-in trusted-local coworld command boundary,
not an added frozen guest frame, Hub endpoint, remote admission path or private
corpus query. The caller must supply current admitted context. Labels grant no
authority; there is no execution, installation, provider disclosure, private
history access or new database. This implements a bounded first slice of the
HyperSkill idea, not the full proposed hypergraph/adaptation system.

Public integration tests in `tests/composition.rs` drive the actual inbox wake:
`composition_guest_persists_reopens_same_ordered_bundle`,
`composition_refuses_context_mismatches_and_set_aside_without_partial_results`,
`composition_member_profiles_and_current_capabilities_filter_every_member`, and
`composition_invalid_writes_are_atomic_and_old_snapshots_roundtrip`.
Run `cargo test --locked --manifest-path coglets/memory/Cargo.toml --features coworld`
with a private `CARGO_TARGET_DIR`. These are public host-seam tests, not a claim
of compiled WAMR bundle execution or deployed runner qualification.

`coworld::cache::LocalCache` embeds in Fast Loop: hydrate authorized committed Memory bytes outside dispatch; 64-cell read-through is in-process only, without I/O/callbacks. Require latest committed revision per read; stale/unhydrated yields None/safe fallback. Refresh clears cells; failed refresh, disconnect/revocation invalidate availability. Hydration is outside sub-50ms reflex budget. Tests print 8192-cell lookup timing, not device SLA. No live installation/authenticated world-memory service is claimed.

## Opt-in retrieval influence (bounded MemCryst slice)

Two additional closed runner-only commands use the same private `memory.command`
inbox and transaction; ordinary `query`, `write`, belief commands and Wasm exports
are unchanged. This is local guest data semantics, not a frozen wire/ABI extension
or an authenticated Hub/CAOS integration. Caller inputs confer no authority; the
runner must authorize the index and every command before admitting the inbox row.

```json
{"version":1,"command":{"op":"influence_query","text":"blue moon","limit":8,"episode":1}}
```
```json
{"version":1,"command":{"op":"influence_feedback","episode":1,"id":"local-1","revision":1,"score_permille":-1000}}
```

`influence_query` calls the unchanged `Index::query(text, limit)` first, then the
SDK influence `Ledger::serve` on exactly those candidates. It cannot add records,
widen the limit, search other corpora or accept caller-supplied candidates.
Replies appear only in an optional `influence` output array:
`{inbox_id,episode,candidates:[{id,revision,weight_ppm}]}`. No text is exported.
Weights and ordering come entirely from `sdk/memory/src/influence.rs`: signed
permille outcomes, four neutral prior outcomes, integer fixed-point weight,
descending weight then ascending ID. Record text/provenance/revision are never
modified by influence. Weights belong to exact revisions, not future writes.

Episodes must be positive and greater than the highest served episode. Empty
queries return no candidates and consume no episode (SDK semantics); they still
refuse zero or already-served episode numbers. Feedback must name an exact served
episode/ID/revision and a currently matching index revision. Unknown, evicted,
wrong-ID, wrong-revision, stale and out-of-range feedback refuse. A second inbox
command repeating even identical feedback returns `Conflict` without changing
anything; an already-committed inbox wake remains the ordinary cursor no-op.
Every refusal aborts the whole batch before file writes, including its cursor.
The runner must not admit invalid commands as a way to advance that cursor.

The canonical SDK ledger is stored as an optional JSON string `influence` inside
`memory-state.json`, omitted until opt-in use. Decode validates both outer state
and inner ledger canonical bytes, including manage/duplicate wakes. Legacy
snapshots and replies remain byte-identical when influence is unused. Both fixed
files are still committed together via existing runtime rollback conventions;
whole-pair rollback/loss has the same recovery limitation described above.
Bounds are unchanged SDK ceilings: 2,048 tracked records, 256 retained episodes,
8 served records/episode, 1,000,000 outcomes/revision and 1 MiB canonical ledger.
Eviction cannot permit episode reuse; folded weights survive. State's byte ceiling
adds `2 * influence::MAX_LEDGER_BYTES` for the escaped optional ledger; output
retains the existing 64 KiB cap. The append-only host inbox is not compacted here.

Run `cargo test --locked --manifest-path coglets/memory/Cargo.toml --test influence_guest`
with a private target directory. Five new host-seam tests cover 50 outcomes,
byte-identical index text, reconstruction from persisted files, bounded ledger
history, duplicate/refused feedback, current revisions, candidate injection,
batch rollback, output-write failure and corrupt restore. These are not claims
of deployed authority, process-crash custody or compiled influence execution.
The existing required `coglets/memory/check.py` all-feature test/clippy gate
includes this new integration target without a workflow change. This slice does
not complete recursive invoke, skill compilation or the broader source idea.

## Belief ledger (DISCERN preserve-at-write, resolve-at-read)

Guest-local data semantics in `src/beliefs.rs`; no new file, host call, authority
or wire change. Three extra closed commands ride the existing `memory.command`
envelope: `belief_append {claim}`, `belief_resolve {query}`, `belief_density
{namespace}`. Claims (`id, namespace, entity, entity_id, attribute, value,
source, timestamp, supersedes[], conflicts_with[], cash_out?`) are append-only and
stored in an optional `beliefs` array of `/data/memory-state.json` (omitted until
first use, so existing snapshots stay byte-identical). Replies go in an optional
`beliefs` array of the candidates file (`{inbox_id, reply}`); rejections are typed
replies, not guest errors, and leave the ledger unchanged. Output enums use
Serde external tags (for example `{"resolved":{"resolution":{"abstain":
{"reason":"no_evidence"}}}}`); predicate inputs use the same external tags
(for example `{"int_range":{"min":0,"max":100}}` or `"present"`).

* Resolution returns the current claim, or a typed `abstain`: `no_evidence`,
  `ambiguous_entity` (several `entity_id`s match) or `unresolved_conflict` (active
  claims disagree on a key, or an explicit `conflicts_with` edge is unsuperseded).
  Only explicit `supersedes` edges retire a claim; history is never deleted.
* `cash_out` is a closed data predicate (`present`, `equals`, `not_equals`,
  `one_of`, `int_range`) over the resolved value of a key. It is never code. An
  append is refused (`invariant_violated`/`cash_out_failed`) if it would break any
  verified claim's cash-out unless that claim is explicitly superseded.
* `belief_density` = unresolved conflicting pairs per 100 active claims, in
  integer milli-units (`per_100_milli`); deterministic over the stored claims.
* Bounds: 256 claims, 512 edges (8 per claim), 16 namespaces, 32 cash-out claims,
  128 KiB of claim bytes. Edges target earlier same-namespace claims only (no
  self or forward edge), so supersession is acyclic. State decode replays every
  append, so tampered or non-canonical claim bytes refuse.

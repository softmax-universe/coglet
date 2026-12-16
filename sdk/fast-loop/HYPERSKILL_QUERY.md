# Offline HyperSkill bundle query

Run from the repository root:

```sh
cargo run --locked -p coglet-fast-loop --example hyperskill_query -- sdk/fast-loop/tests/fixtures/hyperskill_query.json
cargo test --locked -p coglet-fast-loop --test hyperskill_query_cli --test hyperskill
```

The example reads exactly one caller-owned regular JSON file, rebuilds the store
with `Store::from_tables`, and calls `Store::retrieve`. It never opens SQLite,
installs skills, infers edges, calls a provider, or executes any member/composite.
It does not change the input or create sidecars. This is an offline reader, not
a new store/writer, runtime hook, or closure of the broader HyperSkill idea.

## Version 1 request

All fields are required. Unknown fields, duplicate object keys (including escaped
spellings), duplicate context/query set values, invalid names, malformed JSON and
trailing non-whitespace bytes are errors. See the executable fixture for the full
request shape:

- `version`: integer `1`.
- `tables`: the six exported `Tables` arrays (`capsules`, `scope`, `edges`, `atoms`,
  `requirements`, `members`), using the library's tuple row layout. All table row
  checks remain owned by `Store::from_tables`: duplicates, unknown kinds, dangling
  references, gapped/duplicate member positions, invalid grounding strings and
  future revision pins are rejected. Older revision pins load as history and are
  refused as stale during retrieval.
- `context`: `adapter_kind` plus `capabilities`, `domain_tags`, `coglets`, `tools`,
  `facts` arrays. Names use the existing HyperSkill ASCII name grammar (1–64 bytes).
  Each array has at most 16 values, checked before conversion to a set.
- `query`: nonempty `wanted` array (at most 16 unique names) and `max_bundles`
  integer 1–16. Unlike the library's clamping API, the file interface rejects an
  out-of-range bundle limit rather than silently changing it.

## Output and meaning

Success writes one JSON object and newline. `version` is `1`, `store_digest` is
`Store::digest()` (SHA-256 of canonical exported tables), and `retrieval` is the
library's ordered `bundles`, typed `refused`, and `truncated` result. Permuting valid
table rows does not change output. Bundles sort by member count then edge id;
member order follows stored position. One out-of-scope member refuses the entire
edge. `truncated` means additional admissible bundles or refusals exceeded the
library's bounds (16 bundles / 64 refusals).

`grounding_status` is always `caller_supplied_not_independently_verified`.
A syntactically valid trace digest and supplied facts are metadata, not independent
execution evidence, authorization, a promise of safety, or permission to act.
Output contains the supplied identifiers/atoms selected by the query; keep it local
if inputs are private. The store digest is an identity aid, not a signature.

Any invalid input exits nonzero with no stdout. Errors use fixed, bounded messages
on stderr, never payload values, paths, or serde/library diagnostics. The complete
input (including its tail) and response are validated before stdout publication.
An OS-level stdout write failure can still interrupt delivery; there is no output
file or transactional pipe protocol.

## Resource limits

Input is at most 4 MiB (read at most limit + 1), JSON nesting at most 16 containers,
and output at most 128 KiB including newline. The typed parse is bounded by the
input byte ceiling; table row ceilings are checked before building the store:
256 capsules, 256 edges, 16,384 scope rows, 8,192 atom rows, 8,192 requirement rows,
and 2,048 member rows. Library validation additionally limits each set to 16 and
each edge to 8 members. No graph expansion or unbounded query loop is added.

Named subprocess tests cover ordered/canonical output and truncation, whole-bundle
scope refusal, stale pins, corrupt rows with empty stdout, strict decoding,
byte/nesting/cardinality limits, and byte-for-byte input/sidecar immutability.

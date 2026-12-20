# coglet-recall: offline recorded embedding recall

From `sdk/surface-go`:

    go run ./cmd/coglet-recall < cmd/coglet-recall/testdata/synthetic.jsonl
    go test ./cmd/coglet-recall
    go test ./...

The committed fixture emits `cat`, score `2994`, literal text `the cat sat on the
warm mat`, and chance `1000000`. Replaying identical input emits byte-identical
JSON, including a final LF. Tests build and invoke the executable, also compare
`go run` output, and exercise permutations, seed replay, decay and refusals.

This tool calls the shipped [SelectEmbeddingRecall](../../EMBEDDING_RECALL.md)
API. It contains no alternative ranking algorithm. This is an executable slice
of [the memory recall idea](../../../../docs/ideas/memory-recall-and-forgetting.md)
(#382), not completion of the broader idea or evidence of live integration.

## Input contract

No arguments: stdin is UTF-8 NDJSON, one flat JSON object per LF-terminated
line. A final missing LF is refused (even if the last object is valid JSON).
Blank lines, CR-only lines, trailing JSON, malformed/truncated JSON and invalid
UTF-8 or lone escaped UTF-16 surrogates refuse. CRLF works. Surrounding JSON
whitespace is allowed and counts toward byte bounds.

Every field below is required, including zero/empty values. All field names
are exact and case-sensitive. Unknown fields, duplicate keys (including escaped
aliases), null anywhere, nested objects, and incorrect types refuse. There are
no defaults, inferred clocks, or implicit baselines. Integer fields accept only
base-10 JSON integer literals, not fractions/exponents or quoted numbers.

The first and only `query` row supplies:

- `kind`: `"query"`.
- `provenance`: nonempty string, at most 256 UTF-8 bytes. This is the caller's
  literal assertion about the entire export, not verified provenance. If its
  origin is unknown, explicitly say `"unknown"`; null/omission is not accepted.
- `now_ms`, `seed`: uint64, including zero and the full uint64 maximum.
- `text`: string, up to 4096 UTF-8 bytes (empty is allowed).
- `tags`: array of strings, using the SDK tag bounds.
- `limit`: integer 0..8. Zero still validates the entire export.
- `forgetfulness_permille`: integer 0..1000000 (1000 is 1x, zero never forgets).
- `query_key`: exact vector key, using the SDK ID grammar.
- `baseline_ppm`: integer 0..999999; zero is literal. Use 300000 explicitly
  when wanting the Rust store default.

Subsequent rows can interleave `record` and `vector` objects:

- Record fields: `kind: "record"`, `id` (string), `text` (string), `tags`
  (string array), `weight_permille` (uint32), `pinned` (boolean), `last_used_ms`
  (uint64), `stability_ms` (uint64). Every field is required.
- Vector fields: `kind: "vector"`, `key` (string), `vector` (array of 1..64
  signed int16 integers, -32768..32767). Every field is required.

All SDK content/range constraints apply: at most 2048 records and 4096 vectors,
unique valid non-control IDs/keys of 1..128 UTF-8 bytes, record text 1..2048
bytes, weight 1..100000, at most eight tags of 128 bytes and eight distinct tag
terms. `now_ms` must be at least every `last_used_ms`, even for pinned records.
Unused vectors are fully validated. Missing query vector refuses. Missing record
vectors, unequal dimensions and zero norms contribute no embedding relevance.
See the linked SDK documentation for exact cosine, baseline, lexical/tag,
seeded FSRS and descending-score/raw-UTF-8-ID ordering semantics.

Transport limits are inclusive: 16 MiB total input, 16 KiB per line including
LF, and 6145 rows (one query + 2048 records + 4096 vectors). Fixed line storage
and a total-byte reader fence bound input before JSON decoding; array counts
and row counts are checked before growing their typed slices. Oversized data
refuses rather than truncates. Decoding transient storage is bounded by one
line; it never allocates based on an untrusted count. The conservative output
bound is checked before building hit objects or marshaling; output is at most
128 KiB including LF. These are local tool limits, not a new protocol or ABI.

## Output and ownership

One JSON object, after every row and SDK input has passed validation:

    {"caller_supplied_provenance":"...","caller_supplied_now_ms":0,"hits":[{"id":"cat","score":2994,"text":"the cat sat on the warm mat","chance_ppm":1000000}]}

`hits` is an empty array, not null, when no records qualify. Scores/chances and
IDs/text come directly from the SDK. Text and provenance are JSON-escaped but
remain literal caller data, not instructions. Schema/input/SDK refusals exit
nonzero, write a fixed diagnostic to stderr without echoing data, and emit no
success-shaped partial stdout. Output is buffered for one write; an OS pipe or
writer failure can still cause partial delivery and returns nonzero.

The caller must authorize/filter records and vectors before export. Neither
the command nor the SDK verifies provenance or grants embedding authorization.
The command reads only stdin, writes stdout/stderr, and has no network, provider,
wall-clock, secret lookup, journal opening, persistence, prompt injection or
authority change. Event ordering and clock selection are caller responsibilities;
no source labels or timestamps are inferred. Callers decide whether and how
literal returned text is used in any later context.

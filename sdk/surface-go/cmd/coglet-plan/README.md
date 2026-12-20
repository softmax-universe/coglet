# coglet-plan

Compile two explicit local JSON files into one gateway input:

```sh
# From sdk/surface-go:
go run ./cmd/coglet-plan --template standing.json --tail tail.json > input.json
```

`standing.json` has exactly these required, case-sensitive fields:

```json
{"identity":"planner é","instructions":"Use the kit.","kit":["walk","look"],"reply_schema":{"type":"object"}}
```

`identity` and `instructions` are strings. `kit` is an ordered array of strings
(empty arrays and repeated verbs are allowed; it is not a grant or catalog
validator). `reply_schema` is a local JSON value, not a schema validator.

`tail.json` has exactly these required, case-sensitive fields. Each accepts any
value in the subset below, including null:

```json
{"observations":{"tick":1},"events":[],"goals":["look around"],"program":null}
```

## Validation and output

- Each input must be a regular UTF-8 file of at most 1,048,576 bytes, including
  whitespace. No implicit stdin, environment configuration, or directory scan.
- Both documents must be single JSON objects with exactly the fields above.
  Missing/unknown fields, trailing data and duplicate keys at any depth are
  errors. Escaped spellings of the same key count as duplicates.
- The portable PlanningJSON subset is null, booleans, strings, arrays, objects
  with unique string keys, and decimal signed 64-bit integers
  (-9223372036854775808 through 9223372036854775807). Fractional and exponent
  notation are rejected even when mathematically integral. `-0` encodes as `0`.
  There is no float conversion or Unicode normalization. Invalid UTF-8 and
  unpaired UTF-16 surrogate escapes are rejected, not replaced. Values may be
  nested at most 64 levels below the document root.
- After full validation of both files, the existing `PlanningPrompt.GatewayInput`
  serializer builds the exact system/user strings. Kit order is retained;
  nested object keys are sorted by UTF-8 bytes. Changing only the tail preserves
  system bytes. The serializer itself is unchanged.
- Stdout is one compact JSON object containing only `system` and `user` string
  fields, followed by a newline. Decode this outer JSON envelope to obtain the
  exact prompt strings; outer JSON escaping is not part of either prompt.
  Validation failures emit no stdout, a nonzero exit and a generic stderr
  diagnostic that does not echo private file content or paths. Output I/O
  failures also return nonzero (a failing output sink can retain a partial write).

The command only opens inputs for reading. It never modifies them, contacts a
network/provider, spends money, requests grants, schedules work or claims a cache
hit. It does not validate model replies. Existing gateway authorization, byte
budgets, refusal behavior and legacy single-prompt callers are unaffected; this
is an opt-in local compiler, not a gateway request dispatcher. Treat its output
as private prompt data and protect redirected files accordingly.

## Opt-in history-driven catalog

```sh
go run ./cmd/coglet-plan --template standing.json --tail tail.json \
  --catalog-config catalog.json > input.json
```

The config is a third explicit regular UTF-8 file with the same 1,048,576-byte,
JSON-depth, integer, duplicate-key and encoding limits. All fields below are
required and case-sensitive; unknown fields at any level are refused:

```json
{
  "revision": "catalog.v1",
  "expected_revision": "catalog.v1",
  "tools": [
    {"id": "walk", "schema": "{\"type\":\"object\"}"},
    {"id": "look", "schema": "opaque granted UTF-8 bytes\n"}
  ],
  "logical_time": 20,
  "previous_logical_time": 10,
  "window": {"start": 10, "end": 20},
  "history": {
    "coverage": {"start": 0, "end": 20},
    "complete": true,
    "invocations": [{"id": "call.1", "tool_id": "walk", "time": 15}]
  },
  "request_full": [],
  "max_input_bytes": 1048576
}
```

- `revision` pins these exact caller-granted catalog bytes. Do not reuse a revision
  for changed bytes. `expected_revision` must match exactly. Neither is a hash or
  a grant. IDs/revisions are 1..128 ASCII `[A-Za-z0-9_.:-]` bytes.
- `tools` is ordered, at most 128 distinct IDs. Each `schema` is a nonempty opaque
  UTF-8 string of at most 65,536 decoded bytes, at most 1,048,576 decoded schema
  bytes total (the file ceiling also applies). Schema strings are not parsed or
  rewritten; their decoded bytes are restored exactly when included in output.
- Windows are start-inclusive/end-exclusive, nonempty and nonnegative, bounded
  by 9,007,199,254,740,991. All times are caller-defined logical time; no wall clock
  is read. `logical_time` must be at least `previous_logical_time` (nonnegative),
  and at least both the policy window and history coverage ends.
- `history` is null or exactly the object shown. `complete` asserts every call in
  coverage, including failed calls, is recorded. Use false/null for truncated or
  unknown observations. At most 4,096 invocations, with unique IDs, known tool IDs,
  nondecreasing times, and every event inside coverage. Validation cannot prove
  the caller's coverage assertion. Invalid history is refused even if incomplete.
- Only complete coverage of the entire policy `window` permits zero-use schemas
  to become names-only entries. Missing/incomplete/insufficient coverage retains
  the full catalog. Calls outside the policy window do not count as use.
- `request_full` is an array of distinct granted IDs, at most 128; requested
  schemas stay full regardless of usage. Unknown IDs refuse, never grant tools.
- `max_input_bytes` is required in 1..16,777,216, inclusive, counting the combined
  UTF-8 bytes of the assembled system and user strings, not outer JSON framing,
  tokens, provider spend or cache savings. Refusal emits no partial envelope.

The command invokes `ProjectedPlanningCatalog.Assemble`. The gateway envelope
still has only `system` and `user`; revision/history/accounting remain local.
The system string is unchanged. User `observations` becomes
`{"observations": <original observations>, "tool_catalog": [{"id":"walk","schema":"..."},{"id":"look"}]}`;
all other tail fields are preserved. A full entry's `schema` is an opaque string,
not a base64 field. Catalog presentation changes no kit, grant, dispatch or reply
validation. Without `--catalog-config`, legacy output bytes are unchanged.
An explicitly empty flag value refuses rather than silently selecting legacy mode.
Protect all three inputs and output as private caller-owned data.

## Tests

```sh
go test ./cmd/coglet-plan -count=1
go test . -run '^TestPlanning' -count=1
```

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

## Tests

```sh
go test ./cmd/coglet-plan -count=1
go test . -run '^TestPlanning' -count=1
```

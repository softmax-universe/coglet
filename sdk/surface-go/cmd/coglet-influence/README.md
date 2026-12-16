# Offline Go influence replay

Run from `sdk/surface-go` (Go 1.23+):

```sh
go run ./cmd/coglet-influence < records.json > report.json
go test ./cmd/coglet-influence
go test ./...
```

This command starts with an empty Go `InfluenceLedger` and calls its `Serve`,
`RecordOutcome`, `Rank`, and `Digest` APIs. It has no provider, network, clock,
record lookup, persistence, or authority discovery. The caller must export only
identities and text it is authorized to use. This is a local tool format, not a
wire protocol or SDK API. It does not read or modify source files.

## Input

Stdin is exactly one UTF-8 JSON array, in replay order:

```json
[
  {"op":"serve","episode":1,"candidates":[
    {"id":"helpful","revision":1,"text":"original helpful memory"},
    {"id":"unhelpful","revision":1,"text":"original unhelpful memory"}
  ]},
  {"op":"outcome","episode":1,"id":"helpful","revision":1,"score_permille":1000},
  {"op":"outcome","episode":1,"id":"unhelpful","revision":1,"score_permille":-1000},
  {"op":"rank","candidates":[
    {"id":"unhelpful","revision":1},
    {"id":"helpful","revision":1}
  ]}
]
```

- `serve` requires `episode` and `candidates` only (besides `op`). It binds the
  exact episode/ID/revision pairs. Episodes must increase; revisions cannot go
  backwards. A newer served revision resets that ID's influence.
- `outcome` requires `episode`, `id`, `revision`, and signed `score_permille`.
  Scores are in [-1000, 1000]. Only an exactly served pair can receive feedback.
  An identical repeated score is `duplicate`; a different one is refused.
- `rank` requires only `candidates`. Ranking never serves or updates anything.
- Candidates contain required `id` and `revision`, plus optional immutable
  `text`. Text is echoed from that operation, not stored, rewritten, or fetched.
  Text supplied to `serve` is not implicitly carried to a later `rank`.
- Integers preserve their full typed range, including uint64 episode/revision
  identities. IDs and revisions, including zero/invalid values, go through the
  ledger's validation; refusals never fall back to another identity.

## Bounds and failures

The command reads at most 1 MiB + 1 byte, refusing input over 1 MiB. Before
JSON token/schema allocation, a constant-space scan bounds container depth to
4 and operation/candidate object counts. At most 4096 operations and 8 candidates
per operation are accepted. Token validation bounds arrays before typed slice
allocation and checks exact, case-sensitive field names and decoded duplicate
keys (including escaped aliases). Unknown fields, null, missing operation fields,
wrong types, integer overflow, malformed JSON, and trailing data are fatal.
A fatal error writes only a diagnostic to stderr and exits 1, with empty stdout;
no successful report prefix is emitted. Unexpected arguments exit 2.

Well-formed operations refused by the ledger are replay results, not input
errors. The report preserves operation order with zero-based `index`, the parsed
`record`, `status` (`ok`, `applied`, `duplicate`, or `refused`), and the ledger's
`refusal` diagnostic where applicable. Replays continue after a refusal, using
the unchanged ledger. `ranking` contains exact ID/revision, signed `weight_ppm`,
and any supplied text. Weights and tie-breaking come only from the Go API.
The report also includes `last_episode`, `evicted_through`, and the API's
non-security `digest`. Empty rankings may omit `ranking`. Parsed values/text are
preserved, not input whitespace, escape spelling, or object key order.

The ledger retains at most 256 episodes and 2048 records, subject to its snapshot
and outcome caps. Feedback to evicted episodes, unscored stale revisions, wrong
served revisions, or unserved IDs is refused. Already-applied feedback remains a
duplicate even after a newer revision is served. Rank does not assign old
revision weights to new revisions.

## Named acceptance

`TestSubprocessFiftyEpisodesRankingAndDeterminism` builds and executes the actual
command, replays 50 helpful/unhelpful episodes, proves helpful records outrank
unhelpful ones without text mutation, compares to the real Go ledger, and checks
byte-identical repeat reports. `TestSubprocessIdentityRevisionsAndRefusals`
covers revisions, duplicate/conflicting feedback, exact uint64 identities and
refusals. `TestSubprocessEvictionAndAtomicRefusal` checks eviction and unchanged
state after refusal. `TestSubprocessMalformedAndBoundsNoPartialOutput` and
`TestEmptyAndMaximumRecordBoundary` cover malformed and bounded input through the
subprocess, including late errors with no successful output prefix.

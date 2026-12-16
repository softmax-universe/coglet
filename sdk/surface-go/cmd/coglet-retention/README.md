# Offline retention inspection

From `sdk/surface-go`:

```sh
go run ./cmd/coglet-retention --input cmd/coglet-retention/testdata/initialize.jsonl
go test ./cmd/coglet-retention
go test ./...
```

This command reads one existing regular JSONL file and writes one JSON report to
stdout. It opens inputs read-only; it does not overwrite records, authorize
deletion, touch a store, inject prompts, or connect to a network/provider. Errors
exit nonzero with no report on stdout and a generic diagnostic on stderr. Do not
redirect stdout onto the input path: shell redirection can truncate it before the
command starts. Output IDs can be private; callers own where stdout is sent.

## Supported SDK profiles

The merged Go APIs are distinct; this command does not silently combine them:

- `initialize`: `InitializeRetention` seeds episode stability at weight and fact
  stability at four times weight, at caller-supplied logical time `at`.
  `SweepRetention` evaluates the resulting snapshot at `now`.
- `sweep`: `SweepRetention` evaluates exported `RetentionRecord` values at `now`.
  `RetentionDecay` supplies the reported float64 `retention` values. Pinned rows
  report 1 but still undergo all SDK validation. Dropped IDs are only proposals:
  at most `limit` rows strictly below .25, sorted by ID bytes. Equality survives.
  Proposed retained IDs are the complement, including faded rows beyond the
  limit, in input order. Chance rows also retain input order. No repeats fold.
- `chance`: calls `RecallChancePPM` directly for exact integer `chance_ppm`
  (0..1000000), with caller-supplied memory `elapsed_ms` and `stability_ms`.
  All uint64 values are supported, including zero stability (SDK's 1 ms floor)
  and uint64 extremes. Pinned chance is 1000000. There is no fixed-point sweep
  API in this Go SDK: both proposal arrays are empty, not a keep/drop decision.

The float API is not the fixed-point recall store profile. It refuses invalid or
nonrepresentable ratios/initial stability rather than saturating them. This
command does not implement its own curve, scaling, threshold, arithmetic,
reinforcement, or folding. The fixed-point helper receives already-scaled memory
elapsed milliseconds; Go's saturating event-time/forgetfulness conversion is
private, not exported. There is therefore no `forgetfulness` option. Callers own
that conversion/provenance outside this tool; no copied SDK algorithm is added.
`UseRetention` is not exposed: inspecting is not use or reinforcement.

This is an implementation slice of [memory recall and forgetting](../../../../../docs/ideas/memory-recall-and-forgetting.md)
([#382](https://github.com/softmax-universe/coglet/issues/382)), not completion of
that idea. Full-store integration, repeat folding, fixed-point sweep decisions,
reader authorization, witness tracking, live clocks, and persistence are not
supported here. No protocol, ABI or authority boundary is introduced.

## Exact input format

One header object followed by zero to 2048 row objects, one per line. The header
always has exactly `mode`, `at`, `now`, `limit`. All fields are required, with
exact case. `mode` is `initialize`, `sweep` or `chance`; `at` and `now` are finite
nonnegative float64 numbers, `now >= at`. For `sweep`, `at` is the caller's
snapshot watermark, not an inferred timestamp. Every last-used time must also
be <= now (SDK validation). Across separate invocations the caller must preserve
the latest watermark; the tool cannot detect omitted or falsified history.
`limit` is an integer 0..2048. In `chance` all three header numbers must be zero.
No wall clock is read. All clocks, ordering, prior authorization and export
provenance are the caller's responsibility; IDs do not prove any of them.

Initialize rows have exactly `id` (string), `kind` (`episode` or `fact`), `weight`
(positive finite float64), and `pinned` (boolean). Example committed fixture:

```jsonl
{"mode":"initialize","at":0,"now":100,"limit":2}
{"id":"episode","kind":"episode","weight":1,"pinned":false}
{"id":"fact","kind":"fact","weight":1,"pinned":false}
{"id":"promise","kind":"episode","weight":1,"pinned":true}
```

Sweep rows have exactly `id`, `last_used` (finite nonnegative float64 logical
days), `stability` (positive finite float64 in the same unit), and `pinned`:

```jsonl
{"mode":"sweep","at":0,"now":81,"limit":1}
{"id":"old","last_used":0,"stability":1,"pinned":false}
```

Chance rows have exactly `id`, `elapsed_ms` (uint64), `stability_ms` (uint64),
and `pinned`. No event timestamp is inferred from these elapsed values:

```jsonl
{"mode":"chance","at":0,"now":0,"limit":0}
{"id":"episode","elapsed_ms":864000000,"stability_ms":86400000,"pinned":false}
```

IDs follow SDK grammar: 1..128 UTF-8 bytes, no control characters, no duplicate
IDs. Same-content records with distinct IDs remain distinct. Every field rejects
explicit `null`; unknown, missing, duplicate (including escaped aliases),
case-folded, nested, and wrongly typed fields refuse. Integer fields reject
fractions, exponents, strings, signs and out-of-range values. Float fields use
Go's float64 JSON number conversion, including its rounding and underflow rules;
SDK positivity still applies to stability/weight. Invalid UTF-8 and unpaired
escaped UTF-16 surrogates refuse, rather than being repaired.

Input is capped at 1 MiB inclusive; each line is at most 4096 bytes excluding
LF (CR counts toward the bound). Optional final LF is accepted. Blank lines,
truncated JSON and trailing values refuse. Line bytes and row count are checked
before decoding/appending; total bytes are bounded even if the file grows after
stat. Output has a pre-allocation worst-case bound below 4 MiB and is staged
before the sole stdout write. OS output failure may itself cause a partial write;
it is always reported nonzero, never retried as a successful report.

Tests build and execute the real command on the committed synthetic fixture,
check byte-identical replay and unchanged source bytes, and exercise threshold
equality, pinning, order, numerical extremes, stale clocks and parser/resource
limit boundaries. No SDK file is modified by this command leaf.

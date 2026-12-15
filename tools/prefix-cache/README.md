# Offline prefix-cache comparison

This stdlib-only Python 3 tool compares two independently supplied, already
recorded model-call JSONL files. It does not call a provider, collect recordings,
change scheduling or SDK prompts, or measure live performance. It implements only
the offline measurement tooling portion of idea #381, not its real-run acceptance.

## Authorization boundary

The operator must already be authorized to read and analyze both recordings.
This tool grants no recording, provider-disclosure, export, or user-data access
permission. Run locally on access-controlled files, not public CI artifacts.
Prompts, route/mind/kit values, paths, and timestamps are never emitted, nor are
hashes or reversible identifiers. Only whole-file counts, sums, fractions and
fixed labels are output. Aggregate counts can still be sensitive; apply the
recordings' access and retention policy to reports too. The process temporarily
holds private input in memory; this is not a secure-erasure or sandbox tool.
Do not pipe untrusted reports to public logs just because they lack raw text.

## Input schema

Each nonblank UTF-8 JSONL line is one object, in original logical call order:

```json
{"route":"model-config-1","mind":"assistant-1","kit":"verbs-v1","time_ms":0,"prompt":"exact serialized provider input","usage":{"input_tokens":120,"cached_input_tokens":64}}
```

The example is synthetic schema illustration, not a recording or performance
result. Required fields:

- `route`, `mind`, `kit`: nonempty strings. Route must identify the full model,
  provider and cache-affecting configuration; use a new route when it changes.
  Mind identifies the logical assistant; kit identifies the verb/tool revision.
- `time_ms`: nonnegative integer logical timestamp, nondecreasing across the
  entire file, including interleaved routes/minds. Equal timestamps are allowed;
  file order breaks ties. Nothing is sorted or reconstructed.
- `prompt`: exact serialized input string whose UTF-8 bytes are to be compared,
  including tools/schema if relevant. Empty strings are allowed. No Unicode
  normalization, JSON reserialization of this string, tokenization or prompt
  rewriting is done. The operator must ensure this representation is meaningful
  for their provider; byte equality is not proof of provider cache equality.
- Optional `usage`: object with independently optional `input_tokens` and
  `cached_input_tokens`. Missing fields mean unknown, not zero. Counters must be
  integers in `[0, 2^63-1]` (booleans/floats/null rejected). A cached counter
  requires input count on the same record and cannot exceed it. Explicit zero
  is known zero. Input without cached is allowed and remains cache-unknown.

Unknown or duplicate fields, blank lines, invalid UTF-8/surrogates, nonstandard
JSON constants, negative/noninteger times, regressions, invalid usage and resource
exhaustion fail the entire comparison. No partial success report is emitted.
A final line need not end with a newline. Empty files are valid but unknown.

## Running

```sh
python3 tools/prefix-cache/report.py --before /private/before.jsonl --after /private/after.jsonl
python3 -m unittest discover -s tools/prefix-cache -p 'test_*.py' -v
```

Success exits 0 with one compact JSON object on stdout, including a trailing
newline. Invalid arguments/input or limit exhaustion exits 2, empty stdout, and
a fixed diagnostic on stderr without paths or input excerpts. Help exits 0.
No file is modified and no network access is used.

Limits below are per input file unless noted. Flags may lower, never raise,
hard caps. All must be positive integers:

| Flag | Hard cap/default | Meaning |
| --- | ---: | --- |
| `--max-line-bytes` | 1048576 | Encoded JSONL line including newline |
| `--max-total-bytes` | 67108864 | All encoded source bytes including newlines |
| `--max-records` | 100000 | Parsed records |
| `--max-prefix-bytes` | 8388608 | Sum of retained previous prompt UTF-8 bytes over route/mind groups |
| `--max-report-bytes` | 16384 | Entire stdout report including newline |

Binary reads are capped by remaining line/total budget plus a one-byte exhaustion
sentinel before JSON parsing. At the record limit only bounded EOF detection
occurs before rejecting another record. Prompt UTF-8 size is checked before
encoding/retention; the latest prompt replaces the preceding prompt for its
group. Temporary old/new copies and the current bounded JSON line may coexist.
The line/total/record caps also bound decoded metadata, group keys and JSON parse
objects; prefix budget is not a total process RSS limit. Report encoding checks
its budget before buffering each chunk; no report is written until complete.
Both files are streamed separately, not loaded or paired together.

## Interpreting the report

`before` and `after` always have separate record, route, mind, group and source
byte counts. No identity is exposed or matched between files.

`exact_byte_prefix` compares each call only with the immediately previous call
of the same `(route, mind)` in file order, even when other groups interleave.
First calls are cold and excluded from the pair denominator. Kit changes are
counted, not treated as automatic misses: actual bytes determine reuse.
`shared_bytes` sums common leading UTF-8 bytes (possibly ending within a
multibyte code point); `compared_current_prompt_bytes` sums current prompt bytes
for those pairs. Their fraction is null when that denominator is zero. This is
an exact byte reuse opportunity, not a token count or provider hit rate.

`recorded_provider_usage` never derives a hit from prompt equality. Known/unknown
record counts are explicit. Known token sums cover only records with that
counter; no observations gives null, not zero. `paired_*` totals cover only
records with both counters. `cached_token_fraction` is paired cached / paired
input tokens, null on zero denominator. `positive_cached_records` counts paired
records with a positive recorded counter; it is not an inferred cache event.
Coverage is complete only for nonempty files with both counters on every record,
incomplete for partial paired coverage, otherwise unknown.

`comparison` reports after-minus-before byte fractions when both denominators
exist. Provider fraction delta is emitted only for complete provider coverage in
both files with positive paired-input denominators. Otherwise provider outcome is
incomplete (some paired data) or unknown (none), and delta is null. Even complete
means recorded counter coverage, not comparable workloads or causal improvement.
The samples are independent and unmatched: differing counts, routes, kits,
workloads, tokenizer/provider semantics and time windows can confound deltas.
There are no latency, spend, scheduling, significance or live-performance claims.

## Real-recording procedure

1. Obtain owner authorization for the source recordings and intended local
   analysis/report retention. Do not enable new collection or inference here.
2. Export two independent existing windows, before and after the layout change,
   using the schema above and original order. Preserve provider counters as
   actually recorded; omit absent counters. Do not fill unknowns with zero or
   construct counters from matching prompts. Avoid recording unrelated fields.
3. Record privately how routes, workload/windows, serialization, provider counter
   semantics and kit changes were selected. Keep that provenance separate from
   the aggregate report; do not put private identities in PR comments.
4. Run the CLI locally. If a cap fails, select smaller authorized windows and
   disclose their sample boundaries; do not silently truncate or reorder data.
5. Inspect both sample counts, pair denominators, counter coverage and null
   outcomes before interpreting deltas. A small or unmatched sample may be
   inconclusive even with complete counters. Preserve access controls.

The tests use labelled temporary synthetic fixtures and exercise the actual CLI,
sanitization and failure exits. Passing them is tooling acceptance only. No real
recordings are bundled, and no real-run evidence, broad live acceptance or issue
#381 closure is claimed.

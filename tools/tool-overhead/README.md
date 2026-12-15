# Offline unused-tool catalog overhead

Stdlib-only Python 3 CLI for one bounded observation slice of
[idea #659](../../docs/ideas/context-guru-cache-aware-compaction-and-tool-deferral.md).
It reads an explicitly supplied normalized UTF-8 JSONL regular file. It does not
read a live journal, contact a provider, tokenize schemas, mutate prompts, defer
tools, change grants/privacy, or write files. The broader idea remains unshipped.

## Run

```sh
python3 tools/tool-overhead/report.py /path/to/normalized.jsonl --start 10 --end 20
python3 -m unittest discover -s tools/tool-overhead -p test_report.py -v
```

Both window bounds are required nonnegative integers no greater than
9007199254740991, with start < end. The window is start-inclusive/end-exclusive
in caller-defined integer logical time units, applied to request time. Equal
timestamps preserve file order. Output is one deterministic JSON object on
stdout, only after the ENTIRE input validates. Exit 0 means success; exit 2 means
invalid arguments, read failure, malformed/incomplete/inconsistent/oversized
input, with no report on stdout and a diagnostic on stderr. An empty selected
window is valid; a file without requests is not. Do not redirect output over the
input file; shell redirection happens before this program can protect it.

## Normalization contract (version 1)

First line (exact fields):

```json
{"type":"metadata","version":1,"scope_id":"session:1","token_count_basis":"tokenizer:v1"}
```

Every subsequent line is one COMPLETE request, including its complete catalog
and all associated tool invocations (not tool results):

```json
{"type":"request","request_id":"r1","time":10,"catalog_complete":true,"invocations_complete":true,"tools":[{"tool_id":"search:v1","schema_tokens":120},{"tool_id":"read:v1","schema_tokens":80}],"invocations":[{"invocation_id":"call1","tool_id":"search:v1"},{"invocation_id":"call2","tool_id":"search:v1"}]}
{"type":"request","request_id":"r2","time":19,"catalog_complete":true,"invocations_complete":true,"tools":[{"tool_id":"search:v1","schema_tokens":120},{"tool_id":"read:v1","schema_tokens":80}],"invocations":[]}
```

A normalizer must join invocation events to their originating request and wait
until that request's invocation list is known complete. Never turn missing or
unfinished invocation observations into an empty list. Missing catalog data is
not an empty catalog. Both completeness flags must be literal true; false,
null, omitted, or unknown is rejected. This tool validates caller assertions,
not their truth against a provider or journal. Keep the original export for
audit and normalize locally using authorized access; no new export permissions
or privacy exceptions are granted. Prompt, schema, argument, result and secret
text are unnecessary and prohibited by the exact-field schema.

Use one scope and stable token-count convention per input. scope_id identifies
the observation scope; token_count_basis identifies the tokenizer/version and
schema serialization convention chosen by the caller. No tokenizer is guessed.
Count the supplied schema as exposed on EACH request where it actually appears;
do not count available-but-unexposed grants or names-only stubs as full schemas.

All identities (scope_id, token_count_basis, request_id, tool_id, invocation_id)
are 1..128 ASCII letters, digits, underscore, period, colon or hyphen. They must
not contain sensitive text. Request IDs and invocation IDs are unique throughout
the file, including outside the selected window. Repeated calls to one tool are
allowed but need distinct invocation IDs. An invocation must reference a tool
in its own request catalog. No duplicate tool IDs within a catalog.

A stable tool_id binds a specific schema revision under this count convention;
use a different ID when a schema revision changes, even if its token count stays
the same. The same ID must have the same schema_tokens everywhere in the file.
Counts alone cannot verify schema content or ID stability. Counts are supplied
integers in 0..1000000000, never bool/float/string/null. Request time is an
integer in 0..9007199254740991, nondecreasing throughout the file. Different
sessions/clock domains require separate reports; do not merge identities blindly.

All displayed fields are required. Extra and duplicate JSON fields, blank
lines, non-object records, comments, invalid UTF-8, BOM, NaN/Infinity and nested
malformed values are rejected. LF and CRLF work; final LF is optional. JSON
whitespace counts toward the byte bounds. Validation includes all records outside
the requested window, so a truncated/malformed tail cannot yield a partial report.

## Report semantics

Tools are sorted lexicographically by stable ID. For each tool:

- exposures: number of selected requests carrying its schema (once per request).
- invocations: number of associated invocation records, including multiple calls
  per request, regardless of later outcome. Not a success counter.
- requests_with_invocation: number of selected requests with at least one call.
- unused_exposures: exposures minus requests_with_invocation. A later request's
  invocation does not retroactively make an earlier exposure used.
- supplied_schema_tokens: schema_tokens times exposures.
- unused_supplied_schema_tokens: schema_tokens times unused_exposures.

For the two example requests, search:v1 has 2 exposures, 2 invocations, 1 request
with invocation, 1 unused exposure, 240 supplied tokens and 120 unused supplied
tokens. read:v1 has 2 exposures, 0 invocations and 160 unused supplied tokens.
The report totals sum the per-tool counters (requests_with_invocation totals
are tool/request pairs, NOT distinct requests). Tools absent from the selected
window are omitted. selected_requests and validated_requests are separate.
input_sha256 binds the exact validated input bytes; the window, scope and count
basis are echoed for reproducibility.

These are supplied-count accounting totals, NOT measured input/billed tokens,
provider cache savings, dollar cost, safe deferral recommendations, or a claim
that removing tools would preserve behavior. Shared schema framing, caching,
provider discounts and tokenizer differences are not modeled.
accounting_basis is caller_supplied_schema_token_counts and
measured_provider_savings is always null (unknown), never zero or an invented
savings number. A schema used in the past can still be necessary in the future.

## Resource limits

Hard fixed bounds (not disableable CLI knobs):

- 8 MiB input bytes, 64 KiB per record including line ending;
- 10000 requests, 128 catalog tools and 256 invocations per request;
- 10000 distinct tool IDs across the whole file;
- identity/count/time bounds above.

The reader bounds each binary readline before decoding/parsing and rechecks the
running file byte total, in addition to the initial regular-file size. FIFOs and
devices are refused without blocking. All identity tracking is bounded by these
limits; requests are processed incrementally and only aggregate rows retained.
There is no silent truncation, sampling, tail-only mode or partial-success output.
A concurrently modified input is not a transactional snapshot: supply an immutable
export; the digest identifies bytes actually read, not an attestation of its source.

The existing required docs CI gate runs the black-box subprocess suite, including
accounting, window edges, malformed tails, incompleteness, identity/count
inconsistency, exact/over record and request/catalog/invocation/state limits,
file-byte refusal and nonregular files. No frozen runtime/journal/wire contract
is changed by this separate normalized offline format.

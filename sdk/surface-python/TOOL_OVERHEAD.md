# Caller-supplied unused-tool overhead

Import `coglet_surface.tool_overhead` directly; package-root exports are unchanged.
`account_tool_overhead(Observation(...), Window(start, end))` is a pure, offline
report utility for the bounded accounting subset of [idea #659](../../docs/ideas/context-guru-cache-aware-compaction-and-tool-deferral.md).
It does not implement the full idea or close its tracking issue.

Run the [executable example](examples/tool_overhead.py) from the repository root:

```sh
uv run --project sdk/surface-python --locked python sdk/surface-python/examples/tool_overhead.py
```

Construct `CatalogEntry(tool_id, schema_tokens)` for each stable tool version,
`Invocation(invocation_id, tool_id)` for every call (including repeated calls),
and `Request(request_id, time, catalog_complete, invocations_complete, tools,
invocations)` for every supplied request. Wrap these in
`Observation(scope_id, token_count_basis, requests)`. Counts and logical times
must be supplied by the caller; no schema bytes or tokenizer are inspected.
Change the tool ID when a schema's supplied count changes.

## Accounting contract

The window is start-inclusive/end-exclusive and requires `start < end`; equal
endpoints are invalid, unlike a valid window that selects no requests. The entire
observation is validated, including records outside the selected window. Requests
must have nondecreasing times (ties allowed), unique request IDs, globally unique
invocation IDs, and
exactly `True` completeness flags, even for empty catalogs/call lists. Every call
must reference a tool in that request's catalog. Catalog IDs cannot repeat within
a request; schema counts must agree for each tool across the whole observation.

Each catalog entry contributes one exposure and its supplied schema count per
selected request. Calls contribute invocations; any number of calls contributes
only one request-with-invocation. With no call for that tool in the same request,
one unused exposure and its supplied schema count are charged. Later use does
not erase earlier unused exposure. Zero-token entries still count exposures.

`Report.tools` is an immutable tuple sorted by ASCII tool ID; every `ToolRow`
contains `schema_tokens` and `counts`. `Report.totals` sums these counts. Reports
include scope, supplied count basis, window, validated/selected request counts,
and `accounting_basis="caller_supplied_schema_token_counts"`.
`measured_provider_savings` is always `None` (unknown), not zero or an estimate.
Unused supplied counts do not prove provider savings, cache behavior, cost,
latency, or the safety/value of deferring a tool. No input digest is invented.

## Bounds and refusal

Bounds match the Rust, Go and Swift accounting utilities:

| Input | Inclusive bound |
| --- | --- |
| Requests | 1..10,000 |
| Catalog entries per request | 0..128 |
| Invocations per request | 0..256 |
| Distinct tool IDs across observation | 0..10,000 |
| Logical times and window endpoints | 0..9,007,199,254,740,991 |
| Schema tokens per entry | 0..1,000,000,000 |
| Accumulated counter | 0..9,223,372,036,854,775,807 |

IDs and the count basis are 1..128 ASCII characters in `[A-Za-z0-9_.:-]`.
Numeric inputs must be exact Python `int` values: booleans, floats, negatives and
over-bound values are refused. Record types must be the documented dataclasses;
containers must be exact lists or tuples (streams are refused without consuming
them). Constructors merely hold data; the accounting call validates it all.
Invalid/incomplete/inconsistent/oversized input or overflow raises
`ToolOverheadRefused`, a `ValueError`, with no partial report. With legal bounds,
maximum supplied token accumulation is 1.28e15; checked signed-64-bit addition
still defensively refuses overflow. An empty observation is refused; an empty
catalog or a valid window selecting no requests produces known zero totals.

Input is neither changed nor retained. Serialize caller mutation of input lists
with the call. Outputs are detached frozen dataclasses/tuples and repeatable.
The utility performs no network/provider/credential access, grant changes,
projection/history rewriting, auto-wiring, catalog deferral, or ledger writes.

## Verification

```sh
uv run --project sdk/surface-python --locked pytest sdk/surface-python/tests/test_tool_overhead.py -q
uv run --project sdk/surface-python --locked pytest sdk/surface-python/tests -q
python3 scripts/check_structure.py
```

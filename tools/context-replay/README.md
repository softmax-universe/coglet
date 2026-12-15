# Offline context replay

This stdlib-only Python 3 command is a bounded observe-mode deliverable for
[idea #659](../../docs/ideas/context-guru-cache-aware-compaction-and-tool-deferral.md).
It evaluates `pre_expiry` decisions on normalized recorded request inputs. It is
an offline counterfactual using supplied token counts, NOT measured provider
cost, cache hits, or cache savings. No network, inference, tokenizer, summary
generation, secret lookup, production prompt mutation, or trace writes occur.
The broader production compaction/trimming/tool-deferral idea is not shipped.

## Run

From the repository root:

```sh
python3 tools/context-replay/replay.py tools/context-replay/synthetic.jsonl
python3 tools/context-replay/replay.py /path/to/export.normalized.jsonl --ceiling-percent 90
python3 -m unittest discover -s tools/context-replay -p 'test_*.py' -v
```

Output is JSONL on stdout; diagnostics go to stderr. Exit 0 means a complete
valid replay, even if some requests were explicitly `blocked_unknown`. Exit 2
means invalid input or read failure. On failure stdout can contain a valid prefix
of decisions but NEVER a final aggregate: consumers must check both the exit
status and final aggregate. Do not redirect stdout over the original input.
Store outputs separately; keep the original raw export and normalized JSONL for
audit. This command does not copy or redact them. It does not need prompt text;
normalize sensitive exports locally rather than adding secrets to this schema.

## Compare two ceiling policies

Both ceilings are required; equal policies are allowed:

```sh
python3 tools/context-replay/compare.py /path/to/export.normalized.jsonl --ceiling-a 90 --ceiling-b 80
python3 tools/context-replay/compare.py tools/context-replay/synthetic.jsonl --ceiling-a 90 --ceiling-b 80
```

This read-only CLI uses the same bounded reader, schema validation and `Replay`
state machine as `replay.py`. It emits ONE deterministic JSON comparison on stdout
only after the entire archive and both integer policies (1..100) validate. Exit 2
means invalid input/read failure, with no comparison or partial output. Malformed
tails, unfinished runs, mismatched summary sources, out-of-range numbers and
byte/record bounds fail rather than producing a seemingly complete comparison.
It never opens an output file. Do not use shell redirection over the input: a shell
can truncate a file before starting either CLI; the command cannot prevent that.

The report preserves SHA-256 of the exact original input bytes as `input_sha256`,
the supplied ceilings under `policies.a` and `policies.b`, and explicit supplied
assumptions/independent-counterfactual semantics. The input hash is not a provider
receipt, authentication, or a hash of the raw export before normalization.
Each policy reports original, selected, known-selected and comparable-original
supplied input-token totals plus `decisions.preserve`, `decisions.swap` (the
existing replay's `compact`), and `decisions.blocked_unknown` counts. Its full
`selected_input_tokens` is null if ANY request is unknown. Known-selected totals
are never estimates for excluded requests.

`paired` includes only requests with known selected counts under BOTH policies.
It reports that subset's A/B totals, `known_both_requests`,
`excluded_unknown_requests`, and signed `b_minus_a_input_tokens` (B minus A;
negative means B supplied fewer tokens on that subset). With no known pairs the
delta is null, not evidence of zero savings. Asymmetric unknowns are excluded,
never scored as zero tokens. For the synthetic fixture, A=90 has a full total of
230; B=80 has one in-run unknown and a null full total. Over the three known pairs,
A selects 150 and B selects 100 supplied tokens: paired delta -50.

Every request still starts from its ORIGINAL inputs; one policy's choice does not
change the other policy or later requests. No expiry, cache refresh, future
summary or tokenizer observation is inferred. Summary generation cost, output
tokens, cache tiers/prices/hits, semantic fidelity, and live behavior remain
unknown. There are zero provider calls and no provider cache-hit or savings
claims. This is a ceiling-policy comparison, not a production policy deployment,
a tool-deferral benchmark, or a whole-conversation cost simulation. Retained state
is constant-size; aggregate arithmetic uses Python integers and is checked against
the schema-derived maximum of 10000 * 1000000000 supplied tokens (no wrapping).

## Normalize a real export

There is no implicit adapter for a particular provider or Coglet journal format.
Extract recorded request metadata into the schema below in recorded order. Use
one session, one clock domain, and a stable tokenizer/count convention per file.
Convert recorded clocks to nonnegative integer logical units (for example epoch
microseconds); use exactly the same units for expiry and summary readiness.
Do not invent cache-expiry, count, run, or summary provenance if absent: such an
export cannot support this benchmark until that metadata is available. An expiry
is a supplied assumption, not proof that a provider cached anything.

Assign consecutive run ordinals starting at 1 from real run boundaries. Include
both boundaries; never fabricate an end for an unfinished run. A request between
runs has `run: null`; a request inside a run carries its active ordinal. To model
a safe pre-run swap, place the request before `run_start`, not inside that run.
Run means an indivisible logical work unit, not an HTTP connection.

Every request contains its ORIGINAL recorded prefix and total context, plus its
available staged-summary metadata (or explicit null). Prefix identity must bind
the exact summarized source span, not merely a mutable session ID. Assign a new
identity whenever those source bytes change. The summary replaces precisely
`prefix_tokens`; the rest of the request remains intact. Summary identity must
differ from the original, and source identity must match even when the cache is
warm or summary not yet ready. This checks declared provenance, not content.

Each request is an independent counterfactual on its original recorded inputs.
A selected summary does not rewrite later records, clocks, expiries, counts or
prefixes. Normalizers must supply each request's staged summary explicitly;
there is no hidden summary pool or inferred cache refresh. A multi-request total
is the sum of those per-request choices, not a simulated provider conversation
or evidence that a live policy would reproduce those future original requests.

## JSONL schema (version 1)

One object per line, UTF-8. All fields shown are required, and extra or duplicate
fields are rejected. No comments, blank lines, floats, booleans as numbers,
NaN/Infinity, arrays as records, or prompt text fields. Final LF is optional.
Time is nondecreasing across ALL records; equal timestamps retain file order.

Boundary:

```json
{"event":"run_start","time":0,"run":1}
{"event":"run_end","time":12,"run":1}
```

Nested, skipped, repeated, mismatched, out-of-order, or unterminated boundaries
are rejected. Run ordinals are integers in 1..10000, consecutive starts only.

Request (this example is between runs):

```json
{"event":"request","time":20,"run":null,"prefix_id":"p1","prefix_tokens":60,"context_tokens":80,"window_tokens":100,"cache_expires_at":20,"summary":{"id":"s1","source_prefix_id":"p1","tokens":10,"ready_at":5}}
```

- `time`, `cache_expires_at`, `summary.ready_at`: integers in 0..9007199254740991.
- `prefix_id`, `summary.id`, `summary.source_prefix_id`: 1..128 ASCII characters,
  restricted to letters, digits, `_`, `.`, `:`, `-`; no secret-bearing free text.
- `prefix_tokens`, `context_tokens`, `window_tokens`, `summary.tokens`: supplied
  integers in 0..1000000000; window is positive; prefix <= context <= window.
  Context includes the whole original input, including prefix and volatile tail.
- `summary`: null or exactly the four fields shown. `ready_at > time` means staged
  but not available yet. A stale source identity invalidates the whole replay.
- `run`: null between runs; otherwise the exact active integer ordinal.

The hard ceiling is `context_tokens * 100 >= window_tokens * ceiling_percent`,
with integer arithmetic and configurable integer percent 1..100 (default 90).
The prefix is warm exactly when `time < cache_expires_at` (expiry equality is
cold). Decisions:

1. Never compact inside an active run.
2. Preserve a warm prefix below the ceiling, even with a ready summary.
3. Between runs, after expiry OR at the ceiling, admit a ready, matching summary
   only if it reduces the prefix and the resulting context is STRICTLY below the
   ceiling. Selected count = context - prefix + summary tokens.
4. At/above the ceiling without an admissible summary (including in-flight run),
   emit `blocked_unknown` with null selected identity/count. Below the ceiling,
   missing/unready/nonreducing/insufficient summaries preserve the original.

## Accounting, reproducibility, and bounds

Per-step output reports decisions, reasons, source/selected identities, and
original/selected counts. Boundaries are emitted too. The final aggregate has:

- `original_input_tokens`: all recorded request input counts.
- `selected_input_tokens`: the total only if every request has a known selection;
  otherwise null (not zero and not an invented successful compaction).
- `known_selected_input_tokens` and `comparable_original_input_tokens`: sums over
  the SAME known-selection subset only; do not compare the former with the full
  baseline when there are blocked requests.
- `blocked_unknown_requests` and `warm_prefix_preservations`: the latter counts
  warm, below-ceiling requests preserved, including those inside runs.
- `replay_sha256`: SHA-256 over canonical version/config then length-framed raw
  line bytes and canonical per-step output. It binds input whitespace, order and
  decisions, not the filename, wall clock, or stdout destination. Identical bytes
  and config give byte-identical output; the digest is not authentication.

Input is a regular file only, at most 16 MiB, 8192 bytes per line (including LF),
and 10000 records. Reads are capped before parsing, including files that grow.
Before JSON container allocation, depth is capped at 4 and container count at 32
per line; numeric lexemes are capped at 16 characters. The line byte cap bounds
all fields before JSON/string allocation; tighter identity/count bounds apply
after decoding. Retained policy state is constant-size: one run ordinal and
scalar counters, with no unbounded identity sets or record/output accumulation.
The CLI streams output; preserve the complete stdout separately if needed.

## Synthetic fixture and exact totals

`synthetic.jsonl` is intentionally synthetic, not a real measured trace. At the
default 90% ceiling it produces:

| Request | Original | Selected | Decision |
|---|---:|---:|---|
| warm at time 10 | 80 | 80 | preserve |
| expires at time 20 | 80 | 30 | compact |
| exact ceiling at time 21 | 90 | 40 | compact |
| in-flight at time 23 | 80 | 80 | preserve |
| Total | 330 | 230 | 0 blocked, 1 warm preservation |

The 100-token difference is a counterfactual input-count difference on supplied
counts only. Summary generation cost, output tokens, provider cache tier/pricing,
cache write charges, actual cache receipts, model quality, and semantic fidelity
are unknown. No lossless trimming, audit deletion, or live cost saving is claimed.
This tool changes none of the normative [ABI](../../spec/abi.md) or
[capability bindings](../../spec/capabilities/bindings.md); it is not `coglet replay`
and makes no guest state-hash equivalence claim.

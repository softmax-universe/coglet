# Offline Box localization report

Python 3.9+ standard-library CLI for caller-supplied, normalized labeled Box
predictions. This is a bounded offline slice of the
[Box idea](../../docs/ideas/typed-decisions-system-one.md), not an implementation
or qualification of `decide.ask`. It reads no images, journals or credentials,
infers no ground truth, calls no models or network, and executes no actions.
No runtime, SDK export, wire/ABI, authority or default behavior changes.

## Executable example

Save this single line as `boxes.jsonl`:

```jsonl
{"record_id":"example-1","width":100,"height":80,"ground_truth":[0,0,10,10],"prediction":{"status":"predicted","box":[0,0,5,10],"confidence_millionths":800000}}
```

From the repository root:

```sh
python3 tools/decision-box/report.py boxes.jsonl --confidence-threshold-millionths 800000 --confidence-threshold-millionths 900000 --iou-threshold-millionths 500000
python3 tools/decision-box/report.py - --confidence-threshold-millionths 800000 --iou-threshold-millionths 500000 < boxes.jsonl
python3 -m unittest discover -s tools/decision-box -p 'test_*.py' -v
```

The example has IoU `1/2`, one selected/successful record at confidence threshold
800000, and zero selected records at 900000. The latter success rate and mean
IoU are `null`, not perfect scores. Thresholds are required: there are no tuned
or inferred defaults. Up to 32 confidence threshold arguments are allowed before
deduplication; reporting sorts and deduplicates them.

## Exact normalized input contract

One UTF-8 JSON object per LF-delimited line, with exactly these five fields:

- `record_id`: unique complete evaluation identity, 1..128 Unicode scalar values,
  not whitespace-only, without C0/DEL controls. It must distinguish each labeled
  question/image/prediction observation; the tool cannot detect semantically
  duplicated observations under different IDs. Exact spelling is identity;
  no Unicode normalization is applied.
- `width`, `height`: integer image dimensions in `1..2147483647`.
- `ground_truth`: exactly four integer pixel edges `[left, top, right, bottom]`.
  Caller supplies one labeled positive-area box for every record. Missing truth
  and no-object cases are outside this slice and are refused, not inferred.
- `prediction`: one of the following exact forms:
  - `{"status":"predicted","box":[0,0,5,10],"confidence_millionths":800000}`
  - `{"status":"abstained"}` for an explicit abstention.
  - `null` for an explicitly recorded missing prediction.
  Omission of the field is an error, not an implicit missing prediction.

Both box types use integer pixel coordinates, origin at top left, x increasing
rightward and y downward. Rectangles are half-open `[left,right) x [top,bottom)`:
`0 <= left < right <= width`, `0 <= top < bottom <= height`. Equal touching edges
have zero intersection. Equal left/right or top/bottom (zero area), reversed,
negative or out-of-image boxes are invalid. There is no clipping, scaling,
rounding, inclusive-edge `+1`, or normalized 0..1 coordinate conversion.

Confidence and CLI thresholds use exact integer millionths `0..1000000`.
Booleans are not integers. Decimal/exponent JSON numbers, NaN/Infinity, numeric
strings, oversized integers, unknown fields and duplicate keys at any depth are
refused. CLI threshold tokens contain only ASCII decimal digits (at most seven).
No probability distribution or confidence calibration is asserted.

## Report semantics

The JSON report is deterministic for identical input bytes and thresholds, with
sorted keys/record IDs and no timestamp or local path. Raw byte order/whitespace
changes the input SHA-256, but not metrics. Each IoU/rate is an exact reduced
`{"numerator":N,"denominator":D}` fraction, avoiding float rounding and integer
overflow; intermediate arithmetic uses Python arbitrary-precision integers.
The standalone CLI temporarily lifts Python's decimal integer output digit cap
only while serializing the fully validated report, then restores it. Aggregate
fraction denominators can be larger than individual input integers; consumers
must support arbitrary-precision JSON integers for exact report arithmetic.

- `input` retains SHA-256 of all original bytes, byte count and record count.
- `summary` partitions the full denominator into `predicted`, `abstained`, and
  `missing`. Every accepted record has validated ground truth.
- Per-record `iou` is intersection area / union area, or `null` for missing and
  abstained predictions. Reports repeat supplied record IDs, not boxes/images.
- Each `routing` entry selects only predictions with confidence >= the supplied
  threshold. `coverage = selected / all records`; `not_selected` includes low
  confidence, abstentions and missing predictions.
- `localization_successes` counts selected predictions with exact IoU >= the
  supplied IoU threshold. `localization_failures` is selected minus successes.
  `localization_success_among_selected = successes / selected` and
  `mean_iou_among_selected` are `null` for zero selected records.
- Endpoint thresholds are literal: IoU threshold zero accepts even disjoint
  selected predictions; it never turns missing/abstained records into successes.

These are descriptive localization/coverage results on caller-selected labels,
not calibration, generalization, production routing, latency or cost claims.
Missing/abstained predictions are not successful zero-cost decisions; no cost
field or inferred cost is reported. Callers own dataset completeness, label
quality and threshold choice before using evaluation results.

## Validation, resource and privacy boundaries

Full input validation finishes before any report reaches stdout. Success exits
0; invalid/unreadable/over-limit input exits 2 with generic stderr and empty
stdout, including when only the final line is malformed. Errors do not echo
records, IDs, paths or parser excerpts. Reports contain caller-supplied IDs and
an input digest: keep stdout local/private according to the dataset's policy;
the tool never uploads anything.

Inputs are capped at 4 MiB total, 16 KiB per line (including CR/LF delimiters),
and 10,000 records. The binary reader requests at most total cap plus one byte,
counts LF records before splitting/parsing, then bounds each line. Integer JSON
tokens are capped at ten digits excluding a minus sign. Blank lines, empty
input, UTF-8 BOM, invalid UTF-8, trailing junk and excessively nested JSON are
refused. CRLF and an optional final newline are supported. Only the explicit
regular file (opened read-only; devices/FIFOs refused) or explicit stdin is read;
stdin may wait for caller EOF. Output is stdout/stderr only, with no files
created and no input mutation. There is no automatic privacy export.

Acceptance tests cover identical/disjoint/partial/contained/touching boxes,
threshold equality, zero area, large-area overflow resistance, malformed tail,
empty selection, identities, strict JSONL limits, deterministic exact reports,
CLI invocation, input preservation and network/process-call refusal traps.

# coglet-box-export

A bounded, local-only adapter from caller-recorded Go Box answers to the exact
[offline Box reporter JSONL](../../../../tools/offline/box.md). It validates
through the existing `surface.NewBoxQuestion` and `BoxQuestion.Select` at threshold
zero; it does not implement IoU, evaluate localization, calibrate confidence,
call a provider, dispatch a question or execute actions. This is one offline
slice of [the typed decisions idea](../../../../docs/ideas/typed-decisions-system-one.md),
not completion of `decide.ask` or a Choice/Score calibration collector.

## Run

From `sdk/surface-go`:

```sh
go build -o coglet-box-export ./cmd/coglet-box-export
go test ./cmd/coglet-box-export -count=1
./coglet-box-export recorded-boxes.jsonl > normalized-boxes.jsonl
./coglet-box-export - < recorded-boxes.jsonl > normalized-boxes.jsonl
```

Input is explicit UTF-8 JSONL, one object per LF-delimited line. Example:

```jsonl
{"record_id":"example-1","width":100,"height":80,"coordinates":"top_left_half_open_integer_pixels","ground_truth":[0,0,10,10],"expected_binding":{"request_id":"request-1","question_id":"question-1"},"answer":{"status":"answered","rectangle":[0,0,5,10],"confidence_millionths":800000,"binding":{"request_id":"request-1","question_id":"question-1"}}}
```

Output:

```jsonl
{"record_id":"example-1","width":100,"height":80,"ground_truth":[0,0,10,10],"prediction":{"status":"predicted","box":[0,0,5,10],"confidence_millionths":800000}}
```

From the repository root, feed that output to the existing reporter:

```sh
python3 -B -m tools.offline decision box normalized-boxes.jsonl --confidence-threshold-millionths 800000 --confidence-threshold-millionths 900000 --iou-threshold-millionths 500000
```

The reporter (not this exporter) computes IoU `1/2`, one selected record at
800000, and no selected records at 900000. `TestExportFeedsExistingReporter`
and `TestExportKeepsConfidenceAndCoverage` exercise real exporter and Python
reporter subprocesses; Python 3.9+ and Go are required for these tests.

## Exact input contract

Every row has exactly `record_id`, `width`, `height`, `coordinates`,
`ground_truth`, `expected_binding`, and `answer`. No private context or extra
fields are accepted. Nothing is read from images, journals or ambient state.

- `record_id`: unique exact spelling, 1..128 Unicode scalar values, not
  whitespace-only, without C0/DEL controls. No Unicode normalization.
- `width`, `height`: integer dimensions `1..2147483647`.
- `coordinates`: exactly `top_left_half_open_integer_pixels` (SDK `PixelEdges`).
- `ground_truth`: exactly four integer edges `[left,top,right,bottom]`, a
  caller-labeled positive-area box within the explicit dimensions. Required for
  every state; no-object cases and missing labels are outside this slice.
- `expected_binding`: exactly `request_id` and `question_id`, both strings.
  SDK rules apply: at most 1024 UTF-8 bytes each; empty strings opt out of that
  comparison. These are caller correlations, not authenticated provenance,
  freshness or authority. Supply both nonempty IDs to check both correlations.
- `answer`: exactly one of:
  - `null`: explicitly recorded missing prediction;
  - `{"status":"abstained"}`: explicitly recorded abstention;
  - `{"status":"answered","rectangle":[0,0,5,10],"confidence_millionths":800000,"binding":{"request_id":"request-1","question_id":"question-1"}}`:
    a recorded `BoxAnswer`. All fields are required. Its `binding` has exactly
    the same two string fields as `expected_binding`; SDK `Select` checks them.

Both truth and answered rectangles are validated through the SDK, with half-open
pixel edges, `0 <= left < right <= width` and `0 <= top < bottom <= height`.
There is no clipping, scaling, rounding or convention inference. Answer confidence
must be an integer `0..1000000`, preserved exactly even at zero. Invalid geometry,
bindings, missing answer members or malformed confidence refuse the whole input;
they never become abstentions. Explicit missing/abstained rows still validate
question dimensions, convention, expected bindings and truth, but contain no
recorded answer to correlate.

Only the five reporter fields are emitted: `record_id`, `width`, `height`,
`ground_truth`, `prediction`. Input order is preserved. Bindings and convention
are dropped; no context, paths or timestamps are exported. Output still contains
caller IDs and labels and must be kept local/private under the dataset policy.

## Bounds and failure behavior

Input is at most 4 MiB, 10,000 rows and 16 KiB per row including CR/LF delimiters;
CRLF and an optional final LF are accepted. Output is capped at 4 MiB. Decoding
has a maximum depth of 8 and integer tokens have at most ten digits excluding a
minus sign. Duplicate keys (including escaped aliases), unknown fields,
booleans in numeric fields, floats/exponents, oversized numbers, duplicate IDs,
blank rows, empty input, BOM, malformed UTF-8, unpaired surrogate escapes and
trailing junk are refused. Valid surrogate pairs and literal U+FFFD are accepted.

Only an explicitly named regular file (read-only, checked before and after open)
or explicit `-` stdin is read. Devices, directories and FIFOs are refused. Stdin
waits for caller EOF; byte/operation bounds are finite, not a wall-clock timeout.
All rows are validated and output staged before stdout is written: success exits
0, failure exits 2 with a generic diagnostic and no data-dependent excerpts or
paths. Invalid input, including a malformed final row, produces empty stdout.
A downstream write failure can leave bytes already accepted by the output sink;
no stdout stream can roll those bytes back. No files are created by the exporter
and input files are never changed.

`TestExportRejectsBindingAndGeometryErrors`, `TestExportExactReporterSchema` and
`TestExportLateFailureIsAtomic` cover these refusal and privacy boundaries.

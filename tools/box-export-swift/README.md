# Recorded Box export (Swift SDK consumer)

A standalone Swift 6 package that reads an explicit caller-owned labeled JSONL
file and emits the existing [offline localization input](../offline/box.md).
It imports the local `CogletSurface` package and uses `BoxContext`, `BoxAnswer`
and `BoxRouter` at threshold zero. It implements no geometry or report math.
This is a bounded export slice of the [Box idea](../../docs/ideas/typed-decisions-system-one.md),
not a calibration collector, provider, image capture tool or `decide.ask` runtime.

## Run

From the repository root, using Swift 6 and Python 3.9+:

```sh
swift test --package-path tools/box-export-swift
swift run --package-path tools/box-export-swift box-export tools/box-export-swift/Fixtures/half-width.jsonl > boxes.jsonl
python3 -B -m tools.offline decision box boxes.jsonl --confidence-threshold-millionths 800000 --iou-threshold-millionths 500000
```

The fixture yields exact IoU `1/2`. Export first, then report (or use shell
`pipefail` when piping); a reporter must not mistake a failed export for data.
Output contains private caller-supplied IDs and geometry: keep it local under the
dataset's policy. No file is written by the executable itself.

## Exact file schema

Each LF-delimited line is one object with exactly seven fields:

- `record_id`: unique exact UTF-8 identity, 1..128 Unicode scalars, not
  whitespace-only, without C0/DEL controls. Canonically equivalent but byte-distinct
  IDs remain distinct, as in the reporter.
- `width`, `height`: integer pixels within the existing SDK's `1..1000000` bound.
- `ground_truth`: exactly four integer half-open edges `[left,top,right,bottom]`.
- `expected_request_id`, `expected_question_id`: required, nonempty strings,
  each at most the SDK's 1024 UTF-8 bytes. These are caller expectations, not
  authentication or freshness proofs.
- `answer`: exactly one of:
  - `null`: explicitly recorded missing prediction;
  - `{"status":"abstained"}`: explicitly recorded abstention;
  - `{"status":"predicted","box":[0,0,5,10],"confidence_millionths":800000,"request_id":"req","question_id":"question"}`.

Predicted answer IDs must match both expected bindings byte-for-byte. Ground
truth and predictions pass through the SDK at threshold zero: invalid geometry,
confidence or binding refuses the entire export. Valid zero confidence is kept.
The exported five-field row has `prediction` instead of answer/binding fields,
exactly as specified by the reporter. Missing and abstained are distinct; neither
is inferred from invalid/missing fields or SDK refusal. No low-confidence
prediction is filtered. Reporter thresholds remain an explicit separate choice.

There is no clipping, unit inference, scaling, rounding, inclusive-edge `+1`,
IoU calculation or calibration claim. The caller labels positive-area ground
truth and declares integer top-left, rightward/downward half-open pixel units.
No image is read to verify those declarations.

## Finite validation and failure

Input: one explicit regular file opened read-only, at most 4 MiB, 10,000 records,
16 KiB per line including delimiters. CRLF and optional final newline are
supported. No stdin, device/FIFO, directory, implicit file discovery or network.
JSON nesting is at most six; integer tokens have at most ten digits (excluding
minus). Only integer number spelling is allowed: no booleans, decimals,
exponents, NaN, strings-as-numbers or oversized tokens. Duplicate keys (including
escaped spellings), unknown/missing fields, duplicate IDs, blank lines, invalid
UTF-8/BOM and trailing junk refuse the entire file. Input/output/decoder work is
bounded by those caps; normalized output is also capped at 4 MiB and 16 KiB/row.

All rows validate and serialize into bounded memory before stdout publication.
Invalid, unreadable or over-limit input exits 2 with empty stdout and generic
stderr, even for a malformed final line. Diagnostics contain no payload, ID,
path or parser excerpt. A downstream stdout I/O failure cannot roll back bytes
already accepted by the OS; the atomicity promise concerns input validation.
Success exits 0 and produces deterministic sorted-key JSONL, preserving input
row order, exact integer edges/confidence and explicit prediction states.
Inputs are never modified. There are no clocks, model/provider calls, live
dispatch, credentials, subprocesses, image capture or metric calculations.

Acceptance subprocess tests are `testActualExportFeedsReporter`,
`testConfidenceAndExplicitAbstentionPreserved`, `testWrongBindingAndGeometryRefuse`,
`testDuplicateMissingAndUnknownFieldsRefuse`, `testMalformedTailPublishesNothing`,
`testInputBytesUnchanged` and `testBoundsAndEncodingRefuse`. Only the tests invoke
Python to prove compatibility with the real reporter.

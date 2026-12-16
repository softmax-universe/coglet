# Caller-owned Choice and Score calibration records

Opt-in, local collector that writes the existing
[offline decision calibration](../../tools/offline/calibration.md) JSONL from
already-authorized Choice and Score answers. It does not call a provider, parse a
new result format, assign outcomes, recompute calibration statistics, or write
files. `Package.swift` is unchanged.

All supplied data must already be authorized by the caller. Selecting a path,
question identity or recorded answer is not new disclosure permission. Freshness,
legality, grants and effects stay with the caller.

## Run

From the repository root, with Swift 6 and Python 3:

```sh
sh sdk/surface-swift/Examples/CalibrationRecords/run.sh > decisions.jsonl
cmp decisions.jsonl sdk/surface-swift/Examples/CalibrationRecords/expected.jsonl
python3 -B -m tools.offline decision calibration --decisions decisions.jsonl --outcomes sdk/surface-swift/Examples/CalibrationRecords/outcomes.jsonl
swift test --package-path sdk/surface-swift --filter CalibrationRecordsTests
```

The example writes only stdout after the complete batch succeeds. Redirect it
yourself if you want a file. Empty collector output is valid JSONL; the CLI
treats an empty decisions file as a report with no questions.

Hand calculation for the example (question `face.route.v1`): confidence 800,000
and 850,000, labeled true then false, share one bin with mean confidence
825,000, observed accuracy 500,000 and calibration error 325,000. A third
unlabeled 890,000 decision is not in the example file; adding one changes
sample count to 3 and coverage to 666,667, not accuracy or calibration error.

## Contract

Each successful record is exactly the existing three fields, one JSON object per
line, UTF-8, no payloads, candidates, timestamps or inferred correctness:

```json
{"decision_id":"call-1/route","question":"face.route.v1","confidence_millionths":800000}
```

Identities are the offline contract: 1...256 Unicode scalar values, compared and
sorted as raw UTF-8 (no Unicode normalization). Duplicate decision IDs, empty
identities and over-long identities refuse the whole batch. Confidence is the
backend-reported integer millionths already accepted by the existing
`DecisionRouter` / `ScoreRouter` at threshold zero. Ties, zero/low confidence
and non-argmax selections are retained; the collector never picks a new argmax
or applies an operational threshold.

Bool, float and noninteger impostors cannot be represented by the typed
`confidenceMillionths: Int` / `ScoreAnswer` fields. Reject those at the actual
recorded-JSON decoding boundary (`routeRecordedChoice` / `routeRecorded`) before
calling this collector; do not add a second parser.

Fixed limits, not knobs: 8,192 records and 8 MiB of output including newlines.
Callers may only lower both. A later malformed, duplicate, backend-failed or
over-limit recording refuses atomically; no prefix of the JSONL escapes. Inputs
are not mutated. Replay of the same recordings in another order yields the same
sorted bytes.

Outcomes are not produced here. Label them externally against the recorded
answer and pass both files to the existing Python CLI. Missing or null outcomes
lower coverage, not accuracy.

This is independent of other SDK collectors and does not close the broader
typed-decisions learning loop.

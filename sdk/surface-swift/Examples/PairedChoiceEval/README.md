# Recorded paired-order Choice evaluation

Run offline from the repository root with Swift 6 and Python 3 available:

```sh
swift run --package-path sdk/surface-swift/Examples/PairedChoiceEval PairedChoiceEvalExample > paired.jsonl
cmp paired.jsonl sdk/surface-swift/Examples/PairedChoiceEval/expected.jsonl
python3 tools/decision-eval/report.py paired.jsonl --format text
swift test --package-path sdk/surface-swift --filter PairedChoiceEvalTests
```

No third-party package or provider is used. The example only writes stdout after
collection succeeds; the caller chooses whether/where to persist it. The fixture
is the exact existing [report input schema](../../../../tools/decision-eval/README.md),
not a new wire type.

Hand calculation: route-1 selects correct `a` forward but incorrect `b` reverse,
so its worse pick scores 0, not 1/2. Route-2 selects `a` in both orders, scoring 1.
Two complete pairs, four records, one disagreement, one worse-correct case:
aggregate worse accuracy = 1/2. The test invokes the actual Python CLI and checks
those values and byte-identical inputs.

The opt-in value-only collector accepts two explicit recordings per case. Case
ID, original opaque input bytes, correct ID, and reversed candidate IDs must
match exactly. It does not inspect candidate values or establish their legality;
callers build menus from their legal actions. IDs use exact UTF-8 identity, with
no Unicode normalization or position-based remapping. Original input is retained
in the caller's recording and omitted from the evaluation output.

Both full distributions go through the existing Choice validation helper. Integer
millionths exclude nonfinite floating-point values at the API boundary; negative,
over-range, duplicate, missing, unoffered and failed answers are refused. A valid
recorded choice is preserved even for ties, zero confidence, or a non-argmax choice.
No confidence threshold or fallback silently changes the measured pick. Apply
operational confidence policy separately using `DecisionRouter`.

A batch must have 1...5,000 distinct cases and emit at most 4 MiB; callers may
lower both limits. Candidate menus retain the SDK's 2...255 bound; exported labels
also obey the report's 1...128 Unicode scalar, not-whitespace-only restriction.
A failed collection returns no data, including if a later pair fails. Collection
does not call a model, execute actions, schedule, read files, or access credentials.
Caller inputs confer no authority; all freshness, legality, grants and final-effect
checks still apply. This evaluation makes no calibration or position-bias
improvement claim and does not close the broader typed-decisions idea.

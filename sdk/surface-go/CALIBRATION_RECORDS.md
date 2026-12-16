# Caller-owned Choice/Score calibration records

`CollectCalibrationRecords` bridges existing local `ChoiceAnswer` and
`ScoreAnswer` values to the [existing offline calibration format](../../tools/offline/calibration.md#explicit-records).
It returns JSONL bytes, not a report or a file. It never calls a backend, executes
candidate values, discovers journals, labels outcomes or writes to the filesystem.

Supply `CalibrationChoice[T]` with the original `DecisionMenu[T]` and
`CalibrationScore` with the original ordered `ScoreScale`. Each row has an explicit
`DecisionID` (one answered question, unique across both kinds), an exact versioned
`Question` identity, the recorded local `Answer`, and optional `BackendErr`.
Use `CollectCalibrationRecords[int](nil, scores)` for a Score-only collection.
It uses the existing selectors at threshold zero: low confidence, ties and
non-argmax selections are valid; reported confidence is preserved independently
of the probabilities. This is validation for export, not a recommendation to act.

All data must already be authorized by the caller. This helper grants no
execution or disclosure authority. Correlate answers to the original question,
check freshness and retain legality/grant checks at any later effect boundary.
Do not supply private identities merely because they fit the format. Inputs must
not be concurrently mutated; the collector neither mutates nor retains them.

## Executable offline example

Run from the repository root with Go 1.23+ and Python 3. The synthetic program
prints actual collector output. Only the operator's shell writes files, in a
new isolated directory; the collector itself performs no I/O.

```sh
fixture=$(mktemp -d)
export fixture
trap 'rm -rf "$fixture"' EXIT
cat > "$fixture/main.go" <<'GO'
package main

import (
    "fmt"
    surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

func main() {
    menu, err := surface.NewDecisionMenu([]surface.Candidate[string]{
        {Label: "wait", Value: "caller wait"},
        {Label: "move", Value: "caller move"},
    })
    if err != nil { panic(err) }
    scale, err := surface.NewScoreScale([]string{"low", "high"})
    if err != nil { panic(err) }
    data, err := surface.CollectCalibrationRecords(
        []surface.CalibrationChoice[string]{{
            DecisionID: "a", Question: "example.route.v1", Menu: menu,
            Answer: &surface.ChoiceAnswer{Choice: "wait", Confidence: 800000,
                Probabilities: map[string]surface.Millionths{"wait": 100000, "move": 900000}},
        }},
        []surface.CalibrationScore{{
            DecisionID: "b", Question: "example.route.v1", Scale: scale,
            Answer: &surface.ScoreAnswer{Score: 0, Confidence: 850000,
                Probabilities: map[string]surface.Millionths{"low": 500000, "high": 500000}},
        }},
    )
    if err != nil { panic(err) }
    fmt.Print(string(data))
}
GO
(cd sdk/surface-go && go run "$fixture/main.go") > "$fixture/decisions.jsonl"
# Explicit external correctness labels, not inferred from probabilities or selection.
printf '%s\n' \
  '{"decision_id":"a","question":"example.route.v1","correct":true}' \
  '{"decision_id":"b","question":"example.route.v1","correct":false}' \
  > "$fixture/outcomes.jsonl"
python3 -B -m tools.offline decision calibration \
  --decisions "$fixture/decisions.jsonl" --outcomes "$fixture/outcomes.jsonl"
```

The populated bin reports mean confidence `825000`, observed accuracy `500000`
and calibration error `325000`. Removing an outcome makes it unknown, not wrong:
coverage drops, while accuracy uses only remaining explicit boolean labels. An
entirely unlabeled question has unknown (`null`) accuracy/error, not zero.
Question names isolate exact semantics; the caller must change the version when
semantics change. No spelling convention is enforced or version inferred.

## Bounds and atomic refusal

- At most 8192 combined Choice/Score records; at most 8 MiB output including
  JSON escapes and final newlines. The limits are fixed local implementation
  bounds, not wire or ABI changes.
- Both identities contain 1..256 Unicode scalar characters, without trimming,
  normalization or case folding, matching the offline format.
- Duplicate decision IDs, malformed/missing answers, invalid menus/scales,
  backend errors and exceeded limits refuse the entire batch with `nil, error`,
  even if earlier rows were valid. Backend error text is not exported.
- Output is sorted by exact decision ID (UTF-8 lexical order) and contains only
  `decision_id`, `question`, `confidence_millionths`, one object per line. No
  candidate, payload, timestamp, outcome or inferred correctness is included.
  Empty input produces empty output.

This implements only a bounded opt-in SDK export bridge for
[typed decisions](../../docs/ideas/typed-decisions-system-one.md#4-learning-loop),
not the whole learning loop, automatic journal joining, threshold tuning or any
new result parser. Existing offline tools alone compute calibration statistics.

Run `cd sdk/surface-go && go test ./...` for the public example and named
`TestCalibration*` tests. The integration tests invoke the existing Python CLI
with actual collector output and explicit outcomes in an isolated test fixture.

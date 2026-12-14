# Local Box validation and routing

The `surface` package in module
`github.com/softmax-universe/coglet/sdk/surface-go` (Go 1.23+) provides
`NewBoxQuestion` and `BoxQuestion.Select`. These helpers consume caller-owned
values; they do not add a Box wire type, provider binding, decoder or capability.
The existing generated types and frozen protocols are unchanged.

## Coordinates and input contract

Only `PixelEdges` is supported: exact integer pixel edges, top-left origin,
x increasing right, y increasing down, half-open `[Left, Right) x [Top, Bottom)`.
A one-pixel image has the full rectangle `{0, 0, 1, 1}`. Right and Bottom can
reach the image width and height. Each dimension must be positive and at most
`MaxBoxDimension` (2^31-1); all edges are `int64`, validated by comparisons without
subtraction, addition or multiplication, so extreme malformed edges cannot
overflow the validator. Even the largest valid full-image area fits in `int64`.

No convention is guessed or converted. Normalized fractions, inclusive end
coordinates, center/size formats and unspecified units are unsupported. The
caller must know the recorded answer uses the question's convention and image.
When decoding recordings, reject missing edges, fractional numbers, nonfinite
numbers, integer overflow and ambiguous units before constructing `PixelBox`.
This value-only helper cannot recover information discarded by a lossy decoder.
A nil answer, rectangle or confidence is refused. All-zero edges are empty and
refused. No geometry is silently clamped or repaired.

Confidence and threshold reuse `Millionths`: integers from 0 through 1_000_000.
NaN and infinity cannot be represented by this type; never convert floats by
unchecked truncation or rounding. Confidence equal to the threshold selects,
including 0 == 0; lower confidence escalates. Reported confidence is not proof
of calibration or grounding accuracy.

Optional `BoxBinding.RequestID` and `QuestionID` are checked independently by
exact byte equality when nonempty in the question; a missing/mismatched expected
ID refuses the answer. IDs must be valid UTF-8 and at most 1024 bytes. Empty IDs
opt out of that comparison. These checks are not authenticated provenance,
image identity, freshness, legality or authority. Callers retain those duties.

## Usage

```go
import surface "github.com/softmax-universe/coglet/sdk/surface-go"

question, err := surface.NewBoxQuestion(640, 480, surface.PixelEdges,
    surface.BoxBinding{RequestID: "r1", QuestionID: "target"})
if err != nil {
    // Invalid caller configuration; do not use the zero question.
    return err
}
confidence := surface.Millionths(950_000)
recorded := surface.BoxAnswer{
    Rectangle: &surface.PixelBox{Left: 10, Top: 20, Right: 50, Bottom: 60},
    Confidence: &confidence,
    Binding: surface.BoxBinding{RequestID: "r1", QuestionID: "target"},
}
selection := question.Select(&recorded, nil, 900_000)
if rectangle, ok := selection.Candidate(); ok {
    // rectangle is a validated value only. Recheck freshness, permissions and
    // legality separately before using it for any effect.
    _ = rectangle
} else {
    // Caller decides whether/how to escalate; this helper calls nothing.
    _ = selection.Reason()
}
```

`Select` returns existing `Selection[PixelBox]` and `DecisionReason` APIs.
Reasons are `DecisionSelected`, `DecisionInvalidQuestion`,
`DecisionInvalidThreshold`, `DecisionBackendError`, `DecisionInvalidAnswer` or
`DecisionLowConfidence`, in that validation precedence. A refusal exposes only
a zero rectangle with `Candidate()` returning false, never a fallback target.
The question and result are value snapshots; input pointers are neither mutated
nor retained. Do not mutate inputs concurrently during evaluation.

The runnable external-package `ExampleBoxQuestion_Select`, table boundary tests
and `FuzzBoxValidation` cover local semantics. Run `go test ./...` from this
module. Passing these tests qualifies only deterministic local validation and
routing, not provider support, model grounding, calibration, or safe actuation.

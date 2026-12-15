package surface

import (
	"fmt"
	"unicode/utf8"
)

// BoxCoordinates names the caller's coordinate convention. No units are inferred
// or converted. The zero value and every convention other than PixelEdges fail.
type BoxCoordinates string

// PixelEdges means exact integer pixel edges, origin at the top left, x right,
// y down, with half-open coverage [Left, Right) x [Top, Bottom). Right and Bottom
// may equal image width and height. Inclusive, normalized and center/size boxes
// are unsupported; callers must disambiguate them outside this helper.
const PixelEdges BoxCoordinates = "top_left_half_open_integer_pixels"

// MaxBoxDimension bounds each dimension to 2^31-1 pixels. Thus even full-image
// area fits int64. Validation never adds/multiplies untrusted coordinates.
const MaxBoxDimension int64 = 1<<31 - 1

// PixelBox is a value-only rectangle, not a wire type or an action target.
type PixelBox struct {
	Left, Top, Right, Bottom int64
}

// BoxBinding contains optional exact caller-owned correlation IDs. Each ID is
// empty (not checked) or valid UTF-8 of at most 1024 bytes. These are comparisons,
// not authenticated provenance, image identity, freshness or authority proofs.
type BoxBinding struct {
	RequestID  string
	QuestionID string
}

func (b BoxBinding) valid() bool {
	return len(b.RequestID) <= 1024 && utf8.ValidString(b.RequestID) &&
		len(b.QuestionID) <= 1024 && utf8.ValidString(b.QuestionID)
}

// BoxQuestion is an immutable caller-owned image/convention/binding snapshot.
// Its zero value refuses every answer. It dispatches no question or provider IO.
type BoxQuestion struct {
	width, height int64
	binding       BoxBinding
}

// NewBoxQuestion accepts dimensions in [1, MaxBoxDimension] and only PixelEdges.
// Empty binding IDs opt out of that comparison; supplied IDs must occur exactly
// in the answer. Use both IDs when request and question correlation is needed.
func NewBoxQuestion(width, height int64, coordinates BoxCoordinates, binding BoxBinding) (BoxQuestion, error) {
	if width < 1 || width > MaxBoxDimension || height < 1 || height > MaxBoxDimension || coordinates != PixelEdges || !binding.valid() {
		return BoxQuestion{}, fmt.Errorf("box question requires bounded positive dimensions, PixelEdges and valid binding IDs")
	}
	return BoxQuestion{width: width, height: height, binding: binding}, nil
}

// BoxAnswer is a local caller-supplied recorded/decoded value, NOT a decoder or
// provider/wire schema. Nil Rectangle or Confidence means missing. Confidence
// uses the existing fixed-point [0, 1_000_000] Millionths convention: fractions,
// NaN and infinities are not representable. Decoders must reject missing edges,
// fractional/overflowing numbers and ambiguous units BEFORE constructing it;
// never round floats, wrap integers or substitute zero for absent fields.
// Reported confidence says nothing about actual model grounding/calibration.
type BoxAnswer struct {
	Rectangle  *PixelBox
	Confidence *Millionths
	Binding    BoxBinding
}

// DecisionInvalidQuestion means the local Box image/convention was not valid.
const DecisionInvalidQuestion DecisionReason = "invalid_question"

// Select validates geometry and confidence and returns a rectangle only when
// confidence >= threshold (equality selects). All failures return an explicit
// refusal/escalation reason and no rectangle. It never clamps, guesses units,
// calls providers/callbacks, performs effects, or infers grants/authority.
// Inputs must not be concurrently mutated. Neither inputs nor pointees are
// changed or retained; repeated evaluation of identical values is deterministic.
func (q BoxQuestion) Select(answer *BoxAnswer, backendErr error, threshold Millionths) Selection[PixelBox] {
	refuse := func(reason DecisionReason) Selection[PixelBox] { return Selection[PixelBox]{reason: reason} }
	if q.width < 1 || q.width > MaxBoxDimension || q.height < 1 || q.height > MaxBoxDimension {
		return refuse(DecisionInvalidQuestion)
	}
	if !threshold.valid() {
		return refuse(DecisionInvalidThreshold)
	}
	if backendErr != nil {
		return refuse(DecisionBackendError)
	}
	if answer == nil || answer.Rectangle == nil || answer.Confidence == nil || !answer.Confidence.valid() || !answer.Binding.valid() {
		return refuse(DecisionInvalidAnswer)
	}
	if (q.binding.RequestID != "" && q.binding.RequestID != answer.Binding.RequestID) ||
		(q.binding.QuestionID != "" && q.binding.QuestionID != answer.Binding.QuestionID) {
		return refuse(DecisionInvalidAnswer)
	}
	b := *answer.Rectangle
	if b.Left < 0 || b.Top < 0 || b.Left >= b.Right || b.Top >= b.Bottom || b.Right > q.width || b.Bottom > q.height {
		return refuse(DecisionInvalidAnswer)
	}
	if *answer.Confidence < threshold {
		return refuse(DecisionLowConfidence)
	}
	return Selection[PixelBox]{value: b, reason: DecisionSelected}
}

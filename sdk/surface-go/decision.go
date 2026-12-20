package surface

import (
	"fmt"
	"unicode/utf8"
)

// Millionths is a local fixed-point probability in [0, 1_000_000]. All routing
// entry points validate it, including values constructed without a constructor.
// Backend-reported confidence is not evidence of measured calibration.
type Millionths int64

const probabilityScale Millionths = 1_000_000

func (p Millionths) valid() bool { return p >= 0 && p <= probabilityScale }

// Candidate binds an exact label to a caller-owned value. Use pointer values
// when identity matters. Selection never copies or reconstructs the pointee.
type Candidate[T any] struct {
	Label string
	Value T
}

// DecisionMenu is an immutable local snapshot of label/value bindings, not a
// wire question or an authorization. The caller owns current legality, grants,
// effect execution and any fallback. Its zero value refuses all selections.
type DecisionMenu[T any] struct {
	candidates []Candidate[T]
}

// NewDecisionMenu accepts 2..255 distinct, nonempty UTF-8 labels of at most
// 1024 bytes, matching the host choice conventions. Values are shallow-copied;
// the caller must synchronize mutable pointees and recheck legality before use.
func NewDecisionMenu[T any](candidates []Candidate[T]) (DecisionMenu[T], error) {
	if len(candidates) < 2 || len(candidates) > 255 {
		return DecisionMenu[T]{}, fmt.Errorf("decision menu requires 2..255 candidates")
	}
	seen := make(map[string]bool, len(candidates))
	for _, c := range candidates {
		if c.Label == "" || len(c.Label) > 1024 || !utf8.ValidString(c.Label) || seen[c.Label] {
			return DecisionMenu[T]{}, fmt.Errorf("decision menu requires distinct nonempty UTF-8 labels of at most 1024 bytes")
		}
		seen[c.Label] = true
	}
	return DecisionMenu[T]{candidates: append([]Candidate[T](nil), candidates...)}, nil
}

// Labels returns a fresh copy for the caller's question construction. This
// utility does not dispatch a question or decode any provider/wire response.
func (m DecisionMenu[T]) Labels() []string {
	labels := make([]string, len(m.candidates))
	for i, c := range m.candidates {
		labels[i] = c.Label
	}
	return labels
}

// ChoiceAnswer is a local, caller-supplied recorded/decoded value, NOT a public
// wire type. Probabilities must cover exactly the offered labels and sum to
// 1_000_000. Confidence is independent of that distribution, as on the host.
type ChoiceAnswer struct {
	Choice        string
	Probabilities map[string]Millionths
	Confidence    Millionths
}

// DecisionReason is an explicit selection or fallback/escalation reason.
type DecisionReason string

const (
	DecisionSelected         DecisionReason = "selected"
	DecisionInvalidMenu      DecisionReason = "invalid_menu"
	DecisionInvalidThreshold DecisionReason = "invalid_threshold"
	DecisionBackendError     DecisionReason = "backend_error"
	DecisionInvalidAnswer    DecisionReason = "invalid_answer"
	DecisionLowConfidence    DecisionReason = "low_confidence"
)

// Selection exposes a value only after successful selection. No fallback value
// is silently chosen; the caller must branch on Candidate's bool or Reason.
type Selection[T any] struct {
	value  T
	reason DecisionReason
}

func (s Selection[T]) Reason() DecisionReason { return s.reason }

// Candidate returns the exact offered value on success, otherwise T's zero
// value and false. A nil/zero candidate can itself be a successful selection.
func (s Selection[T]) Candidate() (T, bool) {
	return s.value, s.reason == DecisionSelected
}

// Select validates a caller-supplied answer without invoking any backend,
// callback or action. Errors, malformed answers and low confidence only return
// fallback reasons. Equality with the threshold is accepted. Inputs must not be
// concurrently mutated during this call. No retries, network or credential IO.
func (m DecisionMenu[T]) Select(answer *ChoiceAnswer, backendErr error, threshold Millionths) Selection[T] {
	fallback := func(reason DecisionReason) Selection[T] { return Selection[T]{reason: reason} }
	if len(m.candidates) < 2 || len(m.candidates) > 255 {
		return fallback(DecisionInvalidMenu)
	}
	if !threshold.valid() {
		return fallback(DecisionInvalidThreshold)
	}
	if backendErr != nil {
		return fallback(DecisionBackendError)
	}
	if answer == nil || !answer.Confidence.valid() || len(answer.Probabilities) != len(m.candidates) {
		return fallback(DecisionInvalidAnswer)
	}
	var sum Millionths
	var chosen T
	found := false
	for _, c := range m.candidates {
		p, ok := answer.Probabilities[c.Label]
		if !ok || !p.valid() {
			return fallback(DecisionInvalidAnswer)
		}
		sum += p // At most 255 * 1_000_000, well within int64.
		if c.Label == answer.Choice {
			chosen, found = c.Value, true
		}
	}
	if !found || sum != probabilityScale {
		return fallback(DecisionInvalidAnswer)
	}
	if answer.Confidence < threshold {
		return fallback(DecisionLowConfidence)
	}
	return Selection[T]{value: chosen, reason: DecisionSelected}
}

// NoulRoute distinguishes confident false from confident true. Neither is a
// grant or approval to execute effects. Escalation never infers a truth value.
type NoulRoute string

const (
	NoulEscalate NoulRoute = "escalate"
	NoulTrue     NoulRoute = "true"
	NoulFalse    NoulRoute = "false"
)

// RouteNoul routes a local probability of truth using host certainty semantics:
// max(P(true), P(false)). A tie at 500_000 always escalates, even at a low
// threshold. Missing/invalid values, backend errors and low certainty escalate.
func RouteNoul(noul *Millionths, backendErr error, threshold Millionths) NoulRoute {
	if backendErr != nil || noul == nil || !noul.valid() || !threshold.valid() || *noul == probabilityScale/2 {
		return NoulEscalate
	}
	certainty := *noul
	if certainty < probabilityScale-certainty {
		certainty = probabilityScale - certainty
	}
	if certainty < threshold {
		return NoulEscalate
	}
	if *noul > probabilityScale/2 {
		return NoulTrue
	}
	return NoulFalse
}

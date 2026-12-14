package surface

import (
	"fmt"
	"unicode/utf8"
)

// ScoreScale is an immutable local snapshot of ordered labels, not a wire
// question or an authorization. The zero value refuses every answer.
// Callers retain responsibility for legality, grants, execution and fallback.
type ScoreScale struct {
	levels []string
}

// NewScoreScale snapshots 2..255 distinct, nonempty UTF-8 labels of at most
// 1024 bytes each, in caller order. Labels are exact: no Unicode normalization
// or sorting is performed. Ordinals are zero-based, as on the host.
func NewScoreScale(levels []string) (ScoreScale, error) {
	if len(levels) < 2 || len(levels) > 255 {
		return ScoreScale{}, fmt.Errorf("score scale requires 2..255 levels")
	}
	seen := make(map[string]bool, len(levels))
	for _, label := range levels {
		if label == "" || len(label) > 1024 || !utf8.ValidString(label) || seen[label] {
			return ScoreScale{}, fmt.Errorf("score scale requires distinct nonempty UTF-8 labels of at most 1024 bytes")
		}
		seen[label] = true
	}
	return ScoreScale{levels: append([]string(nil), levels...)}, nil
}

// Levels returns a fresh copy in the original order for question construction.
// This utility never dispatches a question or decodes a provider response.
func (s ScoreScale) Levels() []string { return append([]string(nil), s.levels...) }

// ScoreAnswer is a caller-supplied local recorded/decoded value, NOT a wire
// type. Score is a zero-based ordinal, not a normalized probability. Using int
// allows invalid negative/oversized decoded ordinals to be rejected, not wrapped.
// Probabilities must cover every level exactly and total 1_000_000 millionths.
// Confidence is independent of the distribution; it is backend-reported, not
// evidence of measured calibration. No argmax or score/probability agreement
// is required, matching the host validator.
type ScoreAnswer struct {
	Score         int
	Probabilities map[string]Millionths
	Confidence    Millionths
}

// ScoreSelection exposes an ordinal and label only on successful validation
// and routing. A fallback never silently chooses the first (zero) level.
// Its zero value is not a successful selection.
type ScoreSelection struct {
	ordinal int
	label   string
	reason  DecisionReason
}

func (s ScoreSelection) Reason() DecisionReason { return s.reason }

// Level returns the exact offered label and its zero-based ordinal on success;
// otherwise it returns 0, "", false. Even a successful selection grants no
// permission to execute effects.
func (s ScoreSelection) Level() (ordinal int, label string, ok bool) {
	return s.ordinal, s.label, s.reason == DecisionSelected
}

// Select validates and confidence-routes an answer without invoking any
// backend, callback or action. Invalid scales/thresholds, backend errors,
// malformed answers and low confidence return explicit fallback reasons.
// Equality with the threshold is accepted. Inputs must not be concurrently
// mutated during this call; no references to the answer or its map are retained.
func (s ScoreScale) Select(answer *ScoreAnswer, backendErr error, threshold Millionths) ScoreSelection {
	fallback := func(reason DecisionReason) ScoreSelection { return ScoreSelection{reason: reason} }
	if len(s.levels) < 2 || len(s.levels) > 255 {
		return fallback(DecisionInvalidMenu)
	}
	if !threshold.valid() {
		return fallback(DecisionInvalidThreshold)
	}
	if backendErr != nil {
		return fallback(DecisionBackendError)
	}
	if answer == nil || answer.Score < 0 || answer.Score >= len(s.levels) ||
		!answer.Confidence.valid() || len(answer.Probabilities) != len(s.levels) {
		return fallback(DecisionInvalidAnswer)
	}
	var sum Millionths
	for _, label := range s.levels {
		p, ok := answer.Probabilities[label]
		if !ok || !p.valid() {
			return fallback(DecisionInvalidAnswer)
		}
		sum += p // At most 255 * 1_000_000, safely within int64.
	}
	if sum != probabilityScale {
		return fallback(DecisionInvalidAnswer)
	}
	if answer.Confidence < threshold {
		return fallback(DecisionLowConfidence)
	}
	return ScoreSelection{ordinal: answer.Score, label: s.levels[answer.Score], reason: DecisionSelected}
}

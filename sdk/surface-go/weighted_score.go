package surface

import (
	"fmt"
	"math"
	"math/bits"
	"unicode/utf8"
)

// ScoreWeight is a nonnegative fixed-point weight in millionths of a caller's
// unit (1_000_000 means one unit). It is not a probability; values above one
// unit are allowed. Only relative weights within a candidate affect its score.
type ScoreWeight int64

// WeightedScoreTerm binds a unique caller-owned question ID to an ordered scale.
// Higher ordinals are better. Zero-weight questions still require valid answers
// and sufficient independent confidence; zero is not a way to bypass refusal.
type WeightedScoreTerm struct {
	QuestionID string
	Scale      ScoreScale
	Weight     ScoreWeight
}

// WeightedScoreCandidate binds a caller-owned value to its atomic questions.
// Values are shallow-copied; callers own legality, synchronization and execution.
type WeightedScoreCandidate[T any] struct {
	Value T
	Terms []WeightedScoreTerm
}

type weightedScoreEntry[T any] struct {
	value               T
	terms               []WeightedScoreTerm
	weight, denominator uint64
}

// WeightedScoreMenu is an immutable local composition, not a wire question or
// authorization. The zero value refuses. No provider, callbacks, IO or actions
// are invoked. Each candidate is scored by its own weighted mean, not its sum.
type WeightedScoreMenu[T any] struct{ entries []weightedScoreEntry[T] }

func scoreGCD(a, b uint64) uint64 {
	for b != 0 {
		a, b = b, a%b
	}
	return a
}

// NewWeightedScoreMenu snapshots 1..255 candidates and 1..255 total questions.
// IDs must be globally unique, nonempty UTF-8 strings of at most 1024 bytes.
// Each candidate needs positive total weight. Negative weights are rejected.
//
// For each scale, ordinal o on L levels means exactly o/(L-1). This is a
// caller-chosen linear ordinal normalization, NOT a calibrated probability or
// expected value of the distribution. A candidate's exact score is
// sum(w_i * o_i/(L_i-1)) / sum(w_i). No intermediate rounding occurs.
//
// Bounded arithmetic: the LCM D of all (L_i-1) for a candidate, its weight sum
// W, and W*D must fit signed 64-bit positive integers. Inputs exceeding these
// bounds are rejected, even if a particular answer would reduce to a small
// fraction. Comparisons use exact 128-bit products. No arbitrary precision or
// floating point is used. Labels, IDs, candidate order and tie order are exact.
func NewWeightedScoreMenu[T any](candidates []WeightedScoreCandidate[T]) (WeightedScoreMenu[T], error) {
	fail := func() (WeightedScoreMenu[T], error) {
		return WeightedScoreMenu[T]{}, fmt.Errorf("invalid weighted score menu or arithmetic bound exceeded")
	}
	if len(candidates) == 0 || len(candidates) > 255 {
		return fail()
	}
	entries := make([]weightedScoreEntry[T], 0, len(candidates))
	seen := make(map[string]bool)
	for _, c := range candidates {
		if len(c.Terms) == 0 || len(c.Terms) > 255 {
			return fail()
		}
		e := weightedScoreEntry[T]{value: c.Value, denominator: 1}
		for _, t := range c.Terms {
			if t.QuestionID == "" || len(t.QuestionID) > 1024 || !utf8.ValidString(t.QuestionID) || seen[t.QuestionID] || len(seen) == 255 || t.Weight < 0 {
				return fail()
			}
			seen[t.QuestionID] = true
			scale, err := NewScoreScale(t.Scale.Levels())
			if err != nil {
				return fail()
			}
			t.Scale = scale
			w := uint64(t.Weight)
			if w > math.MaxInt64-e.weight {
				return fail()
			}
			e.weight += w
			levels := uint64(len(scale.levels) - 1)
			factor := levels / scoreGCD(e.denominator, levels)
			if e.denominator > math.MaxInt64/factor {
				return fail()
			}
			e.denominator *= factor
			e.terms = append(e.terms, t)
		}
		if e.weight == 0 || e.denominator > math.MaxInt64/e.weight {
			return fail()
		}
		entries = append(entries, e)
	}
	return WeightedScoreMenu[T]{entries: entries}, nil
}

// WeightedScoreRecord is a caller-supplied local answer, NOT a wire type.
// Select requires exactly one record for every question; record order is ignored.
type WeightedScoreRecord struct {
	QuestionID string
	Answer     *ScoreAnswer
}

// DecisionBelowScoreThreshold is an explicit fallback, not a successful choice.
const DecisionBelowScoreThreshold DecisionReason = "below_score_threshold"

// WeightedScoreSelection exposes no value or fraction on fallback. Its zero
// value is not successful. Even success grants no permission for effects.
type WeightedScoreSelection[T any] struct {
	value                  T
	numerator, denominator uint64
	reason                 DecisionReason
}

func (s WeightedScoreSelection[T]) Reason() DecisionReason { return s.reason }
func (s WeightedScoreSelection[T]) Candidate() (T, bool) {
	return s.value, s.reason == DecisionSelected
}

// Fraction returns the exact normalized weighted score (not necessarily reduced)
// only on success. The denominator is positive and numerator <= denominator.
func (s WeightedScoreSelection[T]) Fraction() (numerator, denominator uint64, ok bool) {
	return s.numerator, s.denominator, s.reason == DecisionSelected
}

func compareScoreProducts(a, b, c, d uint64) int {
	ah, al := bits.Mul64(a, b)
	ch, cl := bits.Mul64(c, d)
	if ah < ch || (ah == ch && al < cl) {
		return -1
	}
	if ah > ch || (ah == ch && al > cl) {
		return 1
	}
	return 0
}

// Select validates every record before routing: invalid menu, invalid thresholds,
// backend error, invalid answers, low confidence, then below-score fallback.
// Both thresholds are in [0,1_000_000], inclusive, with equality accepted.
// Confidence is tested independently for EVERY question (including losing
// candidates); it is never averaged or inferred from ordinal/distribution.
// After validation the greatest exact weighted mean wins; exact ties retain
// the first candidate in caller order, regardless of record/map iteration order.
// Inputs must not be concurrently mutated; answer references are not retained.
func (m WeightedScoreMenu[T]) Select(records []WeightedScoreRecord, backendErr error, confidenceThreshold, minimumScore Millionths) WeightedScoreSelection[T] {
	fallback := func(r DecisionReason) WeightedScoreSelection[T] { return WeightedScoreSelection[T]{reason: r} }
	if len(m.entries) == 0 {
		return fallback(DecisionInvalidMenu)
	}
	if !confidenceThreshold.valid() || !minimumScore.valid() {
		return fallback(DecisionInvalidThreshold)
	}
	if backendErr != nil {
		return fallback(DecisionBackendError)
	}
	expected := 0
	for _, e := range m.entries {
		expected += len(e.terms)
	}
	if len(records) != expected {
		return fallback(DecisionInvalidAnswer)
	}
	answers := make(map[string]*ScoreAnswer, len(records))
	for _, r := range records {
		if _, duplicate := answers[r.QuestionID]; duplicate {
			return fallback(DecisionInvalidAnswer)
		}
		answers[r.QuestionID] = r.Answer
	}
	lowConfidence := false
	bestIndex := -1
	var bestN, bestD uint64
	for i, e := range m.entries {
		var n uint64
		for _, t := range e.terms {
			answer, exists := answers[t.QuestionID]
			if !exists {
				return fallback(DecisionInvalidAnswer)
			}
			// Threshold zero separates malformed data from confidence refusal so that
			// later malformed records always take precedence over earlier low confidence.
			selection := t.Scale.Select(answer, nil, 0)
			if selection.Reason() != DecisionSelected {
				return fallback(DecisionInvalidAnswer)
			}
			if answer.Confidence < confidenceThreshold {
				lowConfidence = true
			}
			n += uint64(t.Weight) * uint64(answer.Score) * (e.denominator / uint64(len(t.Scale.levels)-1))
		}
		d := e.weight * e.denominator
		if bestIndex < 0 || compareScoreProducts(n, bestD, bestN, d) > 0 {
			bestIndex, bestN, bestD = i, n, d
		}
	}
	if lowConfidence {
		return fallback(DecisionLowConfidence)
	}
	if compareScoreProducts(bestN, uint64(probabilityScale), bestD, uint64(minimumScore)) < 0 {
		return fallback(DecisionBelowScoreThreshold)
	}
	return WeightedScoreSelection[T]{value: m.entries[bestIndex].value, numerator: bestN, denominator: bestD, reason: DecisionSelected}
}

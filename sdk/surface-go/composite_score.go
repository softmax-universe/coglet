package surface

import (
	"fmt"
	"math"
	"unicode/utf8"
)

// MaxCompositeScoreWeight bounds one positive integer weight so that its
// product with any valid Millionths fits in int64. The aggregate must also fit;
// ComposeScore rejects overflow rather than rescaling or normalizing inputs.
const MaxCompositeScoreWeight int64 = math.MaxInt64 / int64(probabilityScale)

// CompositeScoreComponent names one atomic Noul question and its local weight.
// Names are exact, distinct, nonempty UTF-8 strings of at most 1024 bytes.
// Weights must be in [1, MaxCompositeScoreWeight].
type CompositeScoreComponent struct {
	Name   string
	Weight int64
}

// CompositeScoreAnswer is a local caller-supplied decoded/recorded answer, not
// a wire type. Probabilities must cover exactly the component names. Each is an
// independent probability of truth in integer millionths, NOT a distribution:
// they need not sum to one. Missing values must not be filled with zero.
type CompositeScoreAnswer struct {
	Probabilities map[string]Millionths
}

// CompositeScoreResult is a weighted probability, not effect approval, a grant,
// calibrated confidence, or a routing decision. Its zero value has no score.
type CompositeScoreResult struct {
	probability Millionths
	valid       bool
}

// Probability returns the composed probability and true only after successful
// composition. A valid zero probability is distinct from an invalid result.
func (r CompositeScoreResult) Probability() (Millionths, bool) {
	return r.probability, r.valid
}

// ComposeScore combines 1..255 named atomic Noul answers entirely locally.
// It returns floor(sum(p_i*w_i)/sum(w_i)), rounded down to integer millionths
// (so 0 <= exact mean - result < 1 millionth). All multiplication and addition
// are checked int64 arithmetic. Zero total, overflow, invalid names/weights,
// missing/extra probabilities, malformed answers and backend errors return an
// invalid result plus an error; invalid input is never normalized or clamped.
//
// The same recorded inputs replay identically regardless of component/map
// ordering. No provider, callback, I/O or effect is invoked. Inputs are not
// mutated; callers must not concurrently mutate them during this call. Callers
// retain responsibility for legality, grants, fallback and effect execution.
func ComposeScore(components []CompositeScoreComponent, answer *CompositeScoreAnswer, backendErr error) (CompositeScoreResult, error) {
	fail := func(message string) (CompositeScoreResult, error) {
		return CompositeScoreResult{}, fmt.Errorf("composite score: %s", message)
	}
	if len(components) < 1 || len(components) > 255 {
		return fail("requires 1..255 components")
	}
	if backendErr != nil {
		return CompositeScoreResult{}, fmt.Errorf("composite score backend: %w", backendErr)
	}
	if answer == nil || len(answer.Probabilities) != len(components) {
		return fail("answer must cover exactly the component names")
	}
	seen := make(map[string]bool, len(components))
	var numerator, total int64
	for _, c := range components {
		if c.Name == "" || len(c.Name) > 1024 || !utf8.ValidString(c.Name) || seen[c.Name] {
			return fail("requires distinct nonempty UTF-8 names of at most 1024 bytes")
		}
		seen[c.Name] = true
		if c.Weight < 1 || c.Weight > MaxCompositeScoreWeight {
			return fail("weight outside bounds")
		}
		p, ok := answer.Probabilities[c.Name]
		if !ok || !p.valid() {
			return fail("missing or invalid probability")
		}
		// Check the product explicitly as well as the public weight bound.
		if p != 0 && c.Weight > math.MaxInt64/int64(p) {
			return fail("weighted probability overflow")
		}
		product := int64(p) * c.Weight
		if total > math.MaxInt64-c.Weight || numerator > math.MaxInt64-product {
			return fail("aggregate overflow")
		}
		total += c.Weight
		numerator += product
	}
	if total == 0 {
		return fail("zero total weight")
	}
	return CompositeScoreResult{probability: Millionths(numerator / total), valid: true}, nil
}

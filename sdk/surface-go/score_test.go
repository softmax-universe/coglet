package surface_test

import (
	"errors"
	"fmt"
	"math"
	"reflect"
	"strings"
	"testing"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

func scoreAnswer() *surface.ScoreAnswer {
	return &surface.ScoreAnswer{Score: 1, Probabilities: map[string]surface.Millionths{"low": 250_000, "high": 750_000}, Confidence: 900_000}
}

func requireScoreFallback(t *testing.T, got surface.ScoreSelection, reason surface.DecisionReason) {
	t.Helper()
	if ordinal, label, ok := got.Level(); ok || ordinal != 0 || label != "" || got.Reason() != reason {
		t.Fatalf("fallback exposed level: %d %q %v, reason %q; want %q", ordinal, label, ok, got.Reason(), reason)
	}
}

func TestScoreSizesAndOrdinalLimits(t *testing.T) {
	for _, n := range []int{0, 1, 2, 255, 256} {
		t.Run(fmt.Sprint(n), func(t *testing.T) {
			levels := make([]string, n)
			for i := range levels {
				levels[i] = fmt.Sprint(i)
			}
			s, err := surface.NewScoreScale(levels)
			valid := n >= 2 && n <= 255
			if (err == nil) != valid {
				t.Fatalf("size %d: %v", n, err)
			}
			if !valid {
				requireScoreFallback(t, s.Select(scoreAnswer(), nil, 0), surface.DecisionInvalidMenu)
				return
			}
			ps := make(map[string]surface.Millionths, n)
			for _, label := range levels {
				ps[label] = 0
			}
			ps[levels[0]] = 1_000_000
			for _, ordinal := range []int{-1, 0, n - 1, n, 255, 256, math.MaxInt, math.MinInt} {
				a := &surface.ScoreAnswer{Score: ordinal, Probabilities: ps, Confidence: 1_000_000}
				got := s.Select(a, nil, 1_000_000)
				if ordinal < 0 || ordinal >= n {
					requireScoreFallback(t, got, surface.DecisionInvalidAnswer)
				} else if index, label, ok := got.Level(); !ok || index != ordinal || label != levels[ordinal] || got.Reason() != surface.DecisionSelected {
					t.Fatalf("ordinal %d: %d %q %v %s", ordinal, index, label, ok, got.Reason())
				}
			}
		})
	}
}

func TestScoreLabelsAndExactUnicode(t *testing.T) {
	for _, levels := range [][]string{
		{"", "b"}, {"a", "a"}, {strings.Repeat("x", 1025), "b"},
		{string([]byte{0xff}), "b"}, {strings.Repeat("é", 513), "b"},
	} {
		if _, err := surface.NewScoreScale(levels); err == nil {
			t.Fatalf("accepted invalid labels %q", levels)
		}
	}
	// Canonically equivalent spellings remain distinct; the order is not lexical.
	levels := []string{"高", "é", "e\u0301", strings.Repeat("é", 512)}
	s, err := surface.NewScoreScale(levels)
	if err != nil || !reflect.DeepEqual(s.Levels(), levels) {
		t.Fatalf("Unicode/order: %v %q", err, s.Levels())
	}
	ps := map[string]surface.Millionths{levels[0]: 0, levels[1]: 0, levels[2]: 1_000_000, levels[3]: 0}
	for i, want := range levels {
		a := &surface.ScoreAnswer{Score: i, Probabilities: ps, Confidence: 1_000_000}
		if ordinal, label, ok := s.Select(a, nil, 0).Level(); !ok || ordinal != i || label != want {
			t.Fatalf("Unicode level: %d %q %v", ordinal, label, ok)
		}
	}
	delete(ps, "é")
	ps["É"] = 0
	requireScoreFallback(t, s.Select(&surface.ScoreAnswer{Score: 0, Probabilities: ps}, nil, 0), surface.DecisionInvalidAnswer)
}

func TestScoreMalformedAnswersAndExplicitFallback(t *testing.T) {
	s, _ := surface.NewScoreScale([]string{"low", "high"})
	cases := []struct {
		name   string
		mutate func(*surface.ScoreAnswer)
	}{
		{"nil distribution", func(a *surface.ScoreAnswer) { a.Probabilities = nil }},
		{"empty distribution", func(a *surface.ScoreAnswer) { a.Probabilities = map[string]surface.Millionths{} }},
		{"missing label", func(a *surface.ScoreAnswer) { delete(a.Probabilities, "low") }},
		{"extra zero label", func(a *surface.ScoreAnswer) { a.Probabilities["other"] = 0 }},
		{"substituted label", func(a *surface.ScoreAnswer) { delete(a.Probabilities, "low"); a.Probabilities["other"] = 250_000 }},
		{"sum short", func(a *surface.ScoreAnswer) { a.Probabilities["high"]-- }},
		{"sum over", func(a *surface.ScoreAnswer) { a.Probabilities["high"]++ }},
		{"zero sum", func(a *surface.ScoreAnswer) { a.Probabilities["low"] = 0; a.Probabilities["high"] = 0 }},
		{"negative balanced", func(a *surface.ScoreAnswer) { a.Probabilities["low"] = -1; a.Probabilities["high"] = 1_000_001 }},
		{"probability maximum", func(a *surface.ScoreAnswer) { a.Probabilities["low"] = math.MaxInt64 }},
		{"probability minimum", func(a *surface.ScoreAnswer) { a.Probabilities["low"] = math.MinInt64 }},
		{"negative confidence", func(a *surface.ScoreAnswer) { a.Confidence = -1 }},
		{"excess confidence", func(a *surface.ScoreAnswer) { a.Confidence = 1_000_001 }},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			a := scoreAnswer()
			tc.mutate(a)
			requireScoreFallback(t, s.Select(a, nil, 0), surface.DecisionInvalidAnswer)
		})
	}
	requireScoreFallback(t, s.Select(nil, nil, 0), surface.DecisionInvalidAnswer)
	requireScoreFallback(t, s.Select(scoreAnswer(), errors.New("offline"), 0), surface.DecisionBackendError)
	requireScoreFallback(t, s.Select(nil, errors.New("offline"), 0), surface.DecisionBackendError)
	for _, threshold := range []surface.Millionths{-1, 1_000_001, math.MinInt64, math.MaxInt64} {
		requireScoreFallback(t, s.Select(scoreAnswer(), nil, threshold), surface.DecisionInvalidThreshold)
	}
	var zero surface.ScoreScale
	requireScoreFallback(t, zero.Select(scoreAnswer(), nil, 0), surface.DecisionInvalidMenu)
	var result surface.ScoreSelection
	if _, _, ok := result.Level(); ok {
		t.Fatal("zero result succeeded")
	}
}

func TestScoreConfidenceRoutingBoundaries(t *testing.T) {
	s, _ := surface.NewScoreScale([]string{"low", "high"})
	for _, threshold := range []surface.Millionths{0, 1, 900_000, 1_000_000} {
		for _, confidence := range []surface.Millionths{0, 1, 899_999, 900_000, 900_001, 999_999, 1_000_000} {
			a := scoreAnswer()
			a.Confidence = confidence
			got := s.Select(a, nil, threshold)
			if confidence < threshold {
				requireScoreFallback(t, got, surface.DecisionLowConfidence)
			} else if ordinal, label, ok := got.Level(); !ok || ordinal != 1 || label != "high" {
				t.Fatalf("confidence %d threshold %d rejected", confidence, threshold)
			}
		}
	}
}

func TestScoreOwnsSnapshotAndDoesNotMutateInputs(t *testing.T) {
	levels := []string{"low", "high"}
	s, _ := surface.NewScoreScale(levels)
	levels[1] = "changed"
	exported := s.Levels()
	exported[0] = "also changed"
	if !reflect.DeepEqual(s.Levels(), []string{"low", "high"}) {
		t.Fatal("scale aliases input/output levels")
	}
	a := scoreAnswer()
	before := *a
	before.Probabilities = map[string]surface.Millionths{"low": 250_000, "high": 750_000}
	got := s.Select(a, nil, 900_000)
	if !reflect.DeepEqual(*a, before) {
		t.Fatal("selection mutated answer")
	}
	a.Score, a.Confidence = -1, -1
	a.Probabilities["high"] = -1
	if ordinal, label, ok := got.Level(); !ok || ordinal != 1 || label != "high" {
		t.Fatal("result retained mutable answer")
	}
	// A second call revalidates the changed answer rather than caching success.
	requireScoreFallback(t, s.Select(a, nil, 0), surface.DecisionInvalidAnswer)
}

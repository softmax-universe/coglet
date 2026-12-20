package surface

import (
	"errors"
	"fmt"
	"math"
	"math/big"
	"math/rand"
	"reflect"
	"testing"
)

func wsScale(n int) ScoreScale {
	labels := make([]string, n)
	for i := range labels {
		labels[i] = fmt.Sprint(i)
	}
	s, err := NewScoreScale(labels)
	if err != nil {
		panic(err)
	}
	return s
}
func wsAnswer(n, ordinal int, confidence Millionths) *ScoreAnswer {
	p := make(map[string]Millionths, n)
	for i := 0; i < n; i++ {
		p[fmt.Sprint(i)] = 0
	}
	p["0"] = probabilityScale // Deliberately not argmax of the ordinal.
	return &ScoreAnswer{Score: ordinal, Probabilities: p, Confidence: confidence}
}
func wsMenu(t *testing.T) WeightedScoreMenu[string] {
	t.Helper()
	m, err := NewWeightedScoreMenu([]WeightedScoreCandidate[string]{
		{Value: "first", Terms: []WeightedScoreTerm{{"a", wsScale(3), 1_000_000}, {"b", wsScale(4), 2_000_000}}},
		{Value: "second", Terms: []WeightedScoreTerm{{"c", wsScale(2), 1}}},
	})
	if err != nil {
		t.Fatal(err)
	}
	return m
}
func wsRecords() []WeightedScoreRecord {
	return []WeightedScoreRecord{{"a", wsAnswer(3, 1, 800_000)}, {"b", wsAnswer(4, 2, 900_000)}, {"c", wsAnswer(2, 0, 800_000)}}
}
func wsRefusal(t *testing.T, s WeightedScoreSelection[string], reason DecisionReason) {
	t.Helper()
	if s.Reason() != reason {
		t.Fatalf("reason %q want %q", s.Reason(), reason)
	}
	if v, ok := s.Candidate(); ok || v != "" {
		t.Fatalf("fallback exposed value %q", v)
	}
	if n, d, ok := s.Fraction(); ok || n != 0 || d != 0 {
		t.Fatalf("fallback exposed fraction %d/%d", n, d)
	}
}
func TestWeightedScoreHeterogeneousExactThresholds(t *testing.T) {
	m := wsMenu(t)
	// (1/2 + 2*2/3)/3 = 11/18, no per-term rounding.
	s := m.Select(wsRecords(), nil, 800_000, 611_111)
	if v, ok := s.Candidate(); !ok || v != "first" {
		t.Fatal(v, ok, s.Reason())
	}
	n, d, ok := s.Fraction()
	if !ok || n*18 != d*11 {
		t.Fatal(n, d, ok)
	}
	wsRefusal(t, m.Select(wsRecords(), nil, 800_001, 0), DecisionLowConfidence)
	wsRefusal(t, m.Select(wsRecords(), nil, 0, 611_112), DecisionBelowScoreThreshold)
	// Equality at exactly 1/2, 0 and 1 succeeds.
	for _, ordinal := range []int{0, 1, 2} {
		one, err := NewWeightedScoreMenu([]WeightedScoreCandidate[string]{{Value: "one", Terms: []WeightedScoreTerm{{"q", wsScale(3), 1}}}})
		if err != nil {
			t.Fatal(err)
		}
		s := one.Select([]WeightedScoreRecord{{"q", wsAnswer(3, ordinal, 500_000)}}, nil, 500_000, Millionths(ordinal)*500_000)
		if s.Reason() != DecisionSelected {
			t.Fatal(s.Reason())
		}
	}
}
func TestWeightedScoreTieOrderSnapshotsAndReplay(t *testing.T) {
	terms := []WeightedScoreTerm{{"a", wsScale(3), 7}}
	input := []WeightedScoreCandidate[*int]{{Value: new(int), Terms: terms}, {Value: new(int), Terms: []WeightedScoreTerm{{"b", wsScale(5), 9}}}}
	first := input[0].Value
	m, err := NewWeightedScoreMenu(input)
	if err != nil {
		t.Fatal(err)
	}
	terms[0].QuestionID = "changed"
	terms[0].Scale.levels[0] = "changed"
	input[0].Value = nil
	records := []WeightedScoreRecord{{"b", wsAnswer(5, 2, 1_000_000)}, {"a", wsAnswer(3, 1, 1_000_000)}}
	var prior WeightedScoreSelection[*int]
	for i := 0; i < 100; i++ {
		records[0], records[1] = records[1], records[0]
		s := m.Select(records, nil, 1_000_000, 500_000)
		if v, ok := s.Candidate(); !ok || v != first {
			t.Fatal("tie order or snapshot", s)
		}
		if i > 0 && !reflect.DeepEqual(s, prior) {
			t.Fatal("nondeterministic replay")
		}
		prior = s
	}
}
func TestWeightedScoreConstructorBounds(t *testing.T) {
	good := func() []WeightedScoreCandidate[string] {
		return []WeightedScoreCandidate[string]{{Value: "v", Terms: []WeightedScoreTerm{{"a", wsScale(2), 1}}}}
	}
	tests := map[string]func() []WeightedScoreCandidate[string]{
		"empty":       func() []WeightedScoreCandidate[string] { return nil },
		"empty terms": func() []WeightedScoreCandidate[string] { c := good(); c[0].Terms = nil; return c },
		"negative":    func() []WeightedScoreCandidate[string] { c := good(); c[0].Terms[0].Weight = -1; return c },
		"zero total":  func() []WeightedScoreCandidate[string] { c := good(); c[0].Terms[0].Weight = 0; return c },
		"sum overflow": func() []WeightedScoreCandidate[string] {
			c := good()
			c[0].Terms[0].Weight = math.MaxInt64
			c[0].Terms = append(c[0].Terms, WeightedScoreTerm{"b", wsScale(2), 1})
			return c
		},
		"product overflow": func() []WeightedScoreCandidate[string] {
			c := good()
			c[0].Terms[0].Weight = math.MaxInt64
			c[0].Terms[0].Scale = wsScale(3)
			return c
		},
		"lcm overflow": func() []WeightedScoreCandidate[string] {
			c := good()
			for i, n := range []int{252, 242, 240, 234, 230, 228, 224, 212, 200} {
				c[0].Terms = append(c[0].Terms, WeightedScoreTerm{fmt.Sprint(i), wsScale(n), 0})
			}
			return c
		},
		"empty id": func() []WeightedScoreCandidate[string] { c := good(); c[0].Terms[0].QuestionID = ""; return c },
		"long id": func() []WeightedScoreCandidate[string] {
			c := good()
			c[0].Terms[0].QuestionID = string(make([]byte, 1025))
			return c
		},
		"utf8": func() []WeightedScoreCandidate[string] {
			c := good()
			c[0].Terms[0].QuestionID = string([]byte{255})
			return c
		},
		"duplicate":           func() []WeightedScoreCandidate[string] { c := good(); return append(c, c[0]) },
		"invalid scale":       func() []WeightedScoreCandidate[string] { c := good(); c[0].Terms[0].Scale = ScoreScale{}; return c },
		"too many candidates": func() []WeightedScoreCandidate[string] { return make([]WeightedScoreCandidate[string], 256) },
		"too many terms": func() []WeightedScoreCandidate[string] {
			c := good()
			c[0].Terms = make([]WeightedScoreTerm, 256)
			return c
		},
		"total terms": func() []WeightedScoreCandidate[string] {
			c := good()
			for i := 0; i < 255; i++ {
				c = append(c, WeightedScoreCandidate[string]{Terms: []WeightedScoreTerm{{fmt.Sprint(i), wsScale(2), 1}}})
			}
			return c
		},
	}
	for name, makeInput := range tests {
		t.Run(name, func(t *testing.T) {
			m, err := NewWeightedScoreMenu(makeInput())
			if err == nil {
				t.Fatal("accepted invalid")
			}
			wsRefusal(t, m.Select(nil, nil, 0, 0), DecisionInvalidMenu)
		})
	}
	// Maximum signed weight and 128-bit comparison, with one-unit separation
	// below float64 precision; the second candidate must win, not tie.
	m, err := NewWeightedScoreMenu([]WeightedScoreCandidate[string]{
		{Value: "lower", Terms: []WeightedScoreTerm{{"a", wsScale(2), math.MaxInt64 - 1}, {"b", wsScale(2), 1}}},
		{Value: "higher", Terms: []WeightedScoreTerm{{"c", wsScale(2), math.MaxInt64}}},
	})
	if err != nil {
		t.Fatal(err)
	}
	r := []WeightedScoreRecord{{"a", wsAnswer(2, 1, 1_000_000)}, {"b", wsAnswer(2, 0, 1_000_000)}, {"c", wsAnswer(2, 1, 1_000_000)}}
	if v, ok := m.Select(r, nil, 0, 1_000_000).Candidate(); !ok || v != "higher" {
		t.Fatal(v, ok)
	}
}
func TestWeightedScoreAllFallbacksAndPrecedence(t *testing.T) {
	m := wsMenu(t)
	wsRefusal(t, WeightedScoreSelection[string]{}, "")
	wsRefusal(t, WeightedScoreMenu[string]{}.Select(nil, errors.New("backend"), -1, 0), DecisionInvalidMenu)
	for _, th := range [][2]Millionths{{-1, 0}, {1_000_001, 0}, {0, -1}, {0, 1_000_001}} {
		wsRefusal(t, m.Select(nil, errors.New("backend"), th[0], th[1]), DecisionInvalidThreshold)
	}
	wsRefusal(t, m.Select(nil, errors.New("backend"), 0, 0), DecisionBackendError)
	tests := map[string]func([]WeightedScoreRecord) []WeightedScoreRecord{
		"missing":             func(r []WeightedScoreRecord) []WeightedScoreRecord { return r[:2] },
		"extra":               func(r []WeightedScoreRecord) []WeightedScoreRecord { return append(r, r[0]) },
		"duplicate":           func(r []WeightedScoreRecord) []WeightedScoreRecord { r[2] = r[0]; return r },
		"unknown":             func(r []WeightedScoreRecord) []WeightedScoreRecord { r[2].QuestionID = "unknown"; return r },
		"nil":                 func(r []WeightedScoreRecord) []WeightedScoreRecord { r[2].Answer = nil; return r },
		"negative ordinal":    func(r []WeightedScoreRecord) []WeightedScoreRecord { r[2].Answer.Score = -1; return r },
		"large ordinal":       func(r []WeightedScoreRecord) []WeightedScoreRecord { r[2].Answer.Score = 2; return r },
		"confidence negative": func(r []WeightedScoreRecord) []WeightedScoreRecord { r[2].Answer.Confidence = -1; return r },
		"confidence large":    func(r []WeightedScoreRecord) []WeightedScoreRecord { r[2].Answer.Confidence = 1_000_001; return r },
		"missing probability": func(r []WeightedScoreRecord) []WeightedScoreRecord { delete(r[2].Answer.Probabilities, "0"); return r },
		"extra probability":   func(r []WeightedScoreRecord) []WeightedScoreRecord { r[2].Answer.Probabilities["x"] = 0; return r },
		"unknown probability": func(r []WeightedScoreRecord) []WeightedScoreRecord {
			delete(r[2].Answer.Probabilities, "1")
			r[2].Answer.Probabilities["x"] = 0
			return r
		},
		"bad total":            func(r []WeightedScoreRecord) []WeightedScoreRecord { r[2].Answer.Probabilities["0"] = 0; return r },
		"negative probability": func(r []WeightedScoreRecord) []WeightedScoreRecord { r[2].Answer.Probabilities["1"] = -1; return r },
		"large probability": func(r []WeightedScoreRecord) []WeightedScoreRecord {
			r[2].Answer.Probabilities["0"] = 1_000_001
			return r
		},
	}
	for name, mutate := range tests {
		t.Run(name, func(t *testing.T) {
			r := wsRecords()
			r[0].Answer.Confidence = 0
			wsRefusal(t, m.Select(mutate(r), nil, 900_000, 1_000_000), DecisionInvalidAnswer)
		})
	}
	r := wsRecords()
	r[2].Answer.Confidence = 0
	wsRefusal(t, m.Select(r, nil, 1, 1_000_000), DecisionLowConfidence) // losing candidate refuses
	z, err := NewWeightedScoreMenu([]WeightedScoreCandidate[string]{{Value: "v", Terms: []WeightedScoreTerm{{"a", wsScale(2), 1}, {"z", wsScale(2), 0}}}})
	if err != nil {
		t.Fatal(err)
	}
	wsRefusal(t, z.Select([]WeightedScoreRecord{{"a", wsAnswer(2, 1, 1_000_000)}, {"z", wsAnswer(2, 0, 0)}}, nil, 1, 0), DecisionLowConfidence)
}
func TestWeightedScoreExactRationalOracle(t *testing.T) {
	rng := rand.New(rand.NewSource(42))
	for trial := 0; trial < 200; trial++ {
		cs := make([]WeightedScoreCandidate[int], 3)
		var records []WeightedScoreRecord
		best := new(big.Rat)
		winner := 0
		for i := range cs {
			cs[i].Value = i
			sum := new(big.Rat)
			var total int64
			for j := 0; j < 3; j++ {
				levels := 2 + rng.Intn(8)
				ordinal := rng.Intn(levels)
				w := int64(rng.Intn(1_000_000) + 1)
				id := fmt.Sprintf("%d/%d", i, j)
				cs[i].Terms = append(cs[i].Terms, WeightedScoreTerm{id, wsScale(levels), ScoreWeight(w)})
				records = append(records, WeightedScoreRecord{id, wsAnswer(levels, ordinal, 1_000_000)})
				sum.Add(sum, new(big.Rat).SetFrac64(w*int64(ordinal), int64(levels-1)))
				total += w
			}
			sum.Quo(sum, new(big.Rat).SetInt64(total))
			if i == 0 || sum.Cmp(best) > 0 {
				best.Set(sum)
				winner = i
			}
		}
		m, err := NewWeightedScoreMenu(cs)
		if err != nil {
			t.Fatal(err)
		}
		rng.Shuffle(len(records), func(i, j int) { records[i], records[j] = records[j], records[i] })
		s := m.Select(records, nil, 0, 0)
		v, ok := s.Candidate()
		n, d, _ := s.Fraction()
		if !ok || v != winner || new(big.Rat).SetFrac(new(big.Int).SetUint64(n), new(big.Int).SetUint64(d)).Cmp(best) != 0 {
			t.Fatalf("trial %d: %v %d/%d want %d %s", trial, s, n, d, winner, best)
		}
	}
}

package surface

import (
	"errors"
	"fmt"
	"math"
	"math/big"
	"math/rand"
	"reflect"
	"strings"
	"testing"
)

func TestCompositeScoreExactArithmetic(t *testing.T) {
	for _, tc := range []struct {
		name          string
		weights       []int64
		probabilities []Millionths
		want          Millionths
	}{
		{"zero", []int64{1}, []Millionths{0}, 0},
		{"one millionth", []int64{1}, []Millionths{1}, 1},
		{"certain", []int64{1}, []Millionths{1_000_000}, 1_000_000},
		{"independent certain answers", []int64{2, 3}, []Millionths{1_000_000, 1_000_000}, 1_000_000},
		// (0*1 + 1_000_000*2)/3 = 666666 remainder 2.
		{"unequal rounded down", []int64{1, 2}, []Millionths{0, 1_000_000}, 666666},
		// (1*2 + 2*3)/5 = 1 remainder 3; no intermediate rounding.
		{"sub millionth remainder", []int64{2, 3}, []Millionths{1, 2}, 1},
		{"max weight zero", []int64{MaxCompositeScoreWeight}, []Millionths{0}, 0},
		{"max product", []int64{MaxCompositeScoreWeight}, []Millionths{1_000_000}, 1_000_000},
		{"wide exact numerator", []int64{MaxCompositeScoreWeight, 1}, []Millionths{999999, 1}, 999998},
	} {
		t.Run(tc.name, func(t *testing.T) {
			cs := make([]CompositeScoreComponent, len(tc.weights))
			a := &CompositeScoreAnswer{Probabilities: map[string]Millionths{}}
			for i, w := range tc.weights {
				cs[i] = CompositeScoreComponent{fmt.Sprint(i), w}
				a.Probabilities[cs[i].Name] = tc.probabilities[i]
			}
			r, err := ComposeScore(cs, a, nil)
			if p, ok := r.Probability(); err != nil || !ok || p != tc.want {
				t.Fatalf("got (%d, %v, %v), want %d", p, ok, err, tc.want)
			}
		})
	}
}

func TestCompositeScoreRefusals(t *testing.T) {
	valid := []CompositeScoreComponent{{"a", 1}}
	answer := func(ps map[string]Millionths) *CompositeScoreAnswer { return &CompositeScoreAnswer{ps} }
	for _, tc := range []struct {
		name       string
		components []CompositeScoreComponent
		answer     *CompositeScoreAnswer
	}{
		{"nil components", nil, answer(nil)},
		{"empty components", []CompositeScoreComponent{}, answer(nil)},
		{"too many", make([]CompositeScoreComponent, 256), answer(nil)},
		{"empty name", []CompositeScoreComponent{{"", 1}}, answer(map[string]Millionths{"": 0})},
		{"long name", []CompositeScoreComponent{{strings.Repeat("x", 1025), 1}}, answer(map[string]Millionths{strings.Repeat("x", 1025): 0})},
		{"invalid utf8", []CompositeScoreComponent{{"\xff", 1}}, answer(map[string]Millionths{"\xff": 0})},
		{"duplicate", []CompositeScoreComponent{{"a", 1}, {"a", 2}}, answer(map[string]Millionths{"a": 0, "b": 0})},
		{"zero total", []CompositeScoreComponent{{"a", 0}}, answer(map[string]Millionths{"a": 0})},
		{"zero among positive", []CompositeScoreComponent{{"a", 0}, {"b", 1}}, answer(map[string]Millionths{"a": 0, "b": 0})},
		{"negative weight", []CompositeScoreComponent{{"a", -1}}, answer(map[string]Millionths{"a": 1})},
		{"minimum weight", []CompositeScoreComponent{{"a", math.MinInt64}}, answer(map[string]Millionths{"a": 1})},
		{"over weight bound even with zero", []CompositeScoreComponent{{"a", MaxCompositeScoreWeight + 1}}, answer(map[string]Millionths{"a": 0})},
		{"multiplication overflow attempt", []CompositeScoreComponent{{"a", math.MaxInt64}}, answer(map[string]Millionths{"a": 1_000_000})},
		{"sum overflow", []CompositeScoreComponent{{"a", MaxCompositeScoreWeight}, {"b", MaxCompositeScoreWeight}}, answer(map[string]Millionths{"a": 1_000_000, "b": 1_000_000})},
		{"nil answer", valid, nil},
		{"nil probabilities", valid, answer(nil)},
		{"empty probabilities", valid, answer(map[string]Millionths{})},
		{"missing replaced by extra", valid, answer(map[string]Millionths{"b": 0})},
		{"extra", valid, answer(map[string]Millionths{"a": 0, "b": 0})},
		{"negative probability", valid, answer(map[string]Millionths{"a": -1})},
		{"over probability", valid, answer(map[string]Millionths{"a": 1_000_001})},
		{"maximum probability integer", valid, answer(map[string]Millionths{"a": Millionths(math.MaxInt64)})},
		{"minimum probability integer", valid, answer(map[string]Millionths{"a": Millionths(math.MinInt64)})},
	} {
		t.Run(tc.name, func(t *testing.T) {
			r, err := ComposeScore(tc.components, tc.answer, nil)
			if p, ok := r.Probability(); err == nil || ok || p != 0 {
				t.Fatalf("refusal exposed (%d, %v, %v)", p, ok, err)
			}
		})
	}
	if p, ok := (CompositeScoreResult{}).Probability(); ok || p != 0 {
		t.Fatal("zero result exposes score")
	}
}

func TestCompositeScoreBackendError(t *testing.T) {
	backendErr := errors.New("unavailable")
	r, err := ComposeScore([]CompositeScoreComponent{{"a", 1}}, &CompositeScoreAnswer{map[string]Millionths{"a": 1_000_000}}, backendErr)
	if _, ok := r.Probability(); ok || !errors.Is(err, backendErr) {
		t.Fatalf("backend error lost: %v", err)
	}
}

func TestCompositeScoreBoundsReplayAndNonmutation(t *testing.T) {
	cs := make([]CompositeScoreComponent, 255)
	a := &CompositeScoreAnswer{map[string]Millionths{}}
	for i := range cs {
		cs[i] = CompositeScoreComponent{fmt.Sprint(i), int64(i + 1)}
		a.Probabilities[cs[i].Name] = Millionths(i * 3900)
	}
	// Exactly 1024 bytes and non-ASCII names are accepted without normalization.
	delete(a.Probabilities, cs[0].Name)
	cs[0].Name = strings.Repeat("é", 512)
	a.Probabilities[cs[0].Name] = 0
	before := append([]CompositeScoreComponent(nil), cs...)
	psBefore := make(map[string]Millionths, len(cs))
	for k, v := range a.Probabilities {
		psBefore[k] = v
	}
	want, err := ComposeScore(cs, a, nil)
	if err != nil {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(before, cs) || !reflect.DeepEqual(psBefore, a.Probabilities) {
		t.Fatal("caller input mutated")
	}
	for replay := 0; replay < 10; replay++ {
		for i, j := 0, len(cs)-1; i < j; i, j = i+1, j-1 {
			cs[i], cs[j] = cs[j], cs[i]
		}
		ps := make(map[string]Millionths, len(cs))
		for _, c := range cs {
			ps[c.Name] = a.Probabilities[c.Name]
		}
		got, err := ComposeScore(cs, &CompositeScoreAnswer{ps}, nil)
		if err != nil || got != want {
			t.Fatalf("replay %d: %v %v", replay, got, err)
		}
	}
	bad := append([]CompositeScoreComponent(nil), before...)
	bad[len(bad)-1].Weight = -1
	badBefore := append([]CompositeScoreComponent(nil), bad...)
	if _, err := ComposeScore(bad, a, nil); err == nil {
		t.Fatal("accepted invalid weight")
	}
	if !reflect.DeepEqual(badBefore, bad) || !reflect.DeepEqual(psBefore, a.Probabilities) {
		t.Fatal("refusal mutated inputs")
	}
}

func TestCompositeScoreBigIntegerOracle(t *testing.T) {
	rng := rand.New(rand.NewSource(349))
	for trial := 0; trial < 1000; trial++ {
		cs := make([]CompositeScoreComponent, 1+rng.Intn(255))
		a := &CompositeScoreAnswer{map[string]Millionths{}}
		numerator, total := new(big.Int), new(big.Int)
		for i := range cs {
			w := int64(1) + rng.Int63n(MaxCompositeScoreWeight)
			p := Millionths(rng.Int63n(1_000_001))
			cs[i] = CompositeScoreComponent{fmt.Sprint(i), w}
			a.Probabilities[cs[i].Name] = p
			numerator.Add(numerator, new(big.Int).Mul(big.NewInt(int64(p)), big.NewInt(w)))
			total.Add(total, big.NewInt(w))
		}
		got, err := ComposeScore(cs, a, nil)
		if numerator.IsInt64() && total.IsInt64() {
			want := Millionths(new(big.Int).Quo(numerator, total).Int64())
			if p, ok := got.Probability(); err != nil || !ok || p != want {
				t.Fatalf("trial %d: %v %v want %d", trial, got, err, want)
			}
		} else if _, ok := got.Probability(); err == nil || ok {
			t.Fatalf("trial %d accepted overflow", trial)
		}
	}
}

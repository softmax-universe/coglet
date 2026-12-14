package surface_test

import (
	"errors"
	"fmt"
	"strings"
	"testing"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

func TestDecisionMenuSizesAndLabels(t *testing.T) {
	for _, n := range []int{0, 1, 2, 255, 256} {
		t.Run(fmt.Sprint(n), func(t *testing.T) {
			cs := make([]surface.Candidate[int], n)
			for i := range cs {
				cs[i] = surface.Candidate[int]{Label: fmt.Sprint(i), Value: i}
			}
			m, err := surface.NewDecisionMenu(cs)
			valid := n >= 2 && n <= 255
			if (err == nil) != valid {
				t.Fatalf("size %d: %v", n, err)
			}
			if valid {
				ps := map[string]surface.Millionths{}
				for _, c := range cs {
					ps[c.Label] = 0
				}
				ps[cs[n-1].Label] = 1_000_000
				s := m.Select(&surface.ChoiceAnswer{Choice: cs[n-1].Label, Probabilities: ps, Confidence: 1_000_000}, nil, 1_000_000)
				if v, ok := s.Candidate(); !ok || v != n-1 {
					t.Fatalf("last choice: %v %v", v, ok)
				}
			}
		})
	}
	for _, labels := range [][]string{{"", "b"}, {"a", "a"}, {strings.Repeat("x", 1025), "b"}, {string([]byte{0xff}), "b"}} {
		if _, err := surface.NewDecisionMenu([]surface.Candidate[int]{{Label: labels[0]}, {Label: labels[1]}}); err == nil {
			t.Fatalf("accepted %q", labels)
		}
	}
	if _, err := surface.NewDecisionMenu([]surface.Candidate[int]{{Label: strings.Repeat("x", 1024)}, {Label: "b"}}); err != nil {
		t.Fatal(err)
	}
}

func answer() *surface.ChoiceAnswer {
	return &surface.ChoiceAnswer{Choice: "b", Probabilities: map[string]surface.Millionths{"a": 250_000, "b": 750_000}, Confidence: 900_000}
}

func TestDecisionExactCallerCandidateAndSnapshot(t *testing.T) {
	type action struct {
		ID      int
		Execute func()
	}
	calls := 0
	a, b := &action{ID: 1}, &action{ID: 2, Execute: func() { calls++ }}
	cs := []surface.Candidate[*action]{{Label: "a", Value: a}, {Label: "b", Value: b}}
	m, err := surface.NewDecisionMenu(cs)
	if err != nil {
		t.Fatal(err)
	}
	cs[1] = surface.Candidate[*action]{Label: "changed", Value: a}
	labels := m.Labels()
	labels[1] = "changed"
	if m.Labels()[1] != "b" {
		t.Fatal("labels escaped snapshot")
	}
	s := m.Select(answer(), nil, 900_000)
	v, ok := s.Candidate()
	if !ok || v != b || s.Reason() != surface.DecisionSelected {
		t.Fatal("not exact offered candidate")
	}
	if calls != 0 {
		t.Fatal("selection executed native callback")
	}
}

func TestDecisionThresholdBoundariesAndFallbacks(t *testing.T) {
	m, _ := surface.NewDecisionMenu([]surface.Candidate[int]{{Label: "a", Value: 42}, {Label: "b", Value: 99}})
	for _, confidence := range []surface.Millionths{899_999, 900_000, 900_001, 0, 1_000_000} {
		a := answer()
		a.Confidence = confidence
		s := m.Select(a, nil, 900_000)
		_, ok := s.Candidate()
		if ok != (confidence >= 900_000) {
			t.Fatalf("confidence %d: %v", confidence, s.Reason())
		}
	}
	for _, threshold := range []surface.Millionths{0, 1_000_000} {
		a := answer()
		a.Confidence = threshold
		if _, ok := m.Select(a, nil, threshold).Candidate(); !ok {
			t.Fatalf("threshold %d rejected", threshold)
		}
	}
	cases := []struct {
		name      string
		mutate    func(*surface.ChoiceAnswer)
		err       error
		threshold surface.Millionths
		want      surface.DecisionReason
	}{
		{"unoffered", func(a *surface.ChoiceAnswer) { a.Choice = "c" }, nil, 0, surface.DecisionInvalidAnswer},
		{"missing choice", func(a *surface.ChoiceAnswer) { a.Choice = "" }, nil, 0, surface.DecisionInvalidAnswer},
		{"missing probabilities", func(a *surface.ChoiceAnswer) { a.Probabilities = nil }, nil, 0, surface.DecisionInvalidAnswer},
		{"wrong labels", func(a *surface.ChoiceAnswer) { delete(a.Probabilities, "a"); a.Probabilities["c"] = 250_000 }, nil, 0, surface.DecisionInvalidAnswer},
		{"extra label", func(a *surface.ChoiceAnswer) { a.Probabilities["c"] = 0 }, nil, 0, surface.DecisionInvalidAnswer},
		{"wrong sum", func(a *surface.ChoiceAnswer) { a.Probabilities["b"]-- }, nil, 0, surface.DecisionInvalidAnswer},
		{"negative probability", func(a *surface.ChoiceAnswer) { a.Probabilities["a"] = -1; a.Probabilities["b"] = 1_000_001 }, nil, 0, surface.DecisionInvalidAnswer},
		{"excess probability", func(a *surface.ChoiceAnswer) { a.Probabilities["a"] = 1_000_001 }, nil, 0, surface.DecisionInvalidAnswer},
		{"negative confidence", func(a *surface.ChoiceAnswer) { a.Confidence = -1 }, nil, 0, surface.DecisionInvalidAnswer},
		{"excess confidence", func(a *surface.ChoiceAnswer) { a.Confidence = 1_000_001 }, nil, 0, surface.DecisionInvalidAnswer},
		{"backend error", func(a *surface.ChoiceAnswer) {}, errors.New("offline failure"), 0, surface.DecisionBackendError},
		{"low confidence", func(a *surface.ChoiceAnswer) { a.Confidence = 899_999 }, nil, 900_000, surface.DecisionLowConfidence},
		{"negative threshold", func(a *surface.ChoiceAnswer) {}, nil, -1, surface.DecisionInvalidThreshold},
		{"excess threshold", func(a *surface.ChoiceAnswer) {}, nil, 1_000_001, surface.DecisionInvalidThreshold},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			a := answer()
			tc.mutate(a)
			s := m.Select(a, tc.err, tc.threshold)
			if v, ok := s.Candidate(); ok || v != 0 || s.Reason() != tc.want {
				t.Fatalf("fallback leaked candidate: %v %v %v", v, ok, s.Reason())
			}
		})
	}
	if s := m.Select(nil, nil, 0); s.Reason() != surface.DecisionInvalidAnswer {
		t.Fatal(s.Reason())
	}
	var zero surface.DecisionMenu[int]
	if s := zero.Select(answer(), nil, 0); s.Reason() != surface.DecisionInvalidMenu {
		t.Fatal(s.Reason())
	}
	var selection surface.Selection[int]
	if _, ok := selection.Candidate(); ok {
		t.Fatal("zero selection succeeded")
	}
}

func TestDecisionNilCandidateIsValid(t *testing.T) {
	m, _ := surface.NewDecisionMenu([]surface.Candidate[*int]{{Label: "a"}, {Label: "b"}})
	v, ok := m.Select(answer(), nil, 0).Candidate()
	if !ok || v != nil {
		t.Fatal("nil value confused with fallback")
	}
}

func TestNoulConfidenceIsNotApproval(t *testing.T) {
	for _, tc := range []struct {
		p, threshold surface.Millionths
		want         surface.NoulRoute
	}{
		{0, 1_000_000, surface.NoulFalse}, {1_000_000, 1_000_000, surface.NoulTrue},
		{100_000, 900_000, surface.NoulFalse}, {900_000, 900_000, surface.NoulTrue},
		{899_999, 900_000, surface.NoulEscalate}, {900_001, 900_000, surface.NoulTrue},
		{100_001, 900_000, surface.NoulEscalate}, {99_999, 900_000, surface.NoulFalse},
		{500_000, 0, surface.NoulEscalate}, {500_001, 0, surface.NoulTrue},
		{-1, 0, surface.NoulEscalate}, {1_000_001, 0, surface.NoulEscalate},
		{1_000_000, -1, surface.NoulEscalate}, {1_000_000, 1_000_001, surface.NoulEscalate},
	} {
		if got := surface.RouteNoul(&tc.p, nil, tc.threshold); got != tc.want {
			t.Fatalf("%+v: %s", tc, got)
		}
	}
	p := surface.Millionths(1_000_000)
	if surface.RouteNoul(nil, nil, 0) != surface.NoulEscalate || surface.RouteNoul(&p, errors.New("backend"), 0) != surface.NoulEscalate {
		t.Fatal("missing/error did not escalate")
	}
}

func ExampleDecisionMenu_Select() {
	type move struct{ Name string }
	left, wait := &move{"left"}, &move{"wait"}
	menu, err := surface.NewDecisionMenu([]surface.Candidate[*move]{{Label: "left", Value: left}, {Label: "wait", Value: wait}})
	if err != nil {
		panic(err)
	}
	// Caller-supplied recording; no backend is called by the helper.
	recorded := &surface.ChoiceAnswer{Choice: "left", Probabilities: map[string]surface.Millionths{"left": 950_000, "wait": 50_000}, Confidence: 950_000}
	selection := menu.Select(recorded, nil, 900_000)
	if candidate, ok := selection.Candidate(); ok {
		fmt.Println(candidate == left, candidate.Name)
	} else {
		fmt.Println("scripted fallback:", selection.Reason())
	}
	// Caller still checks current legality/grants before executing anything.

	// Output: true left
}

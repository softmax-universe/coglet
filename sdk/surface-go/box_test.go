package surface_test

import (
	"errors"
	"fmt"
	"math"
	"reflect"
	"testing"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

func boxFixture(t *testing.T) (surface.BoxQuestion, surface.BoxAnswer) {
	t.Helper()
	binding := surface.BoxBinding{RequestID: "request-1", QuestionID: "target"}
	q, err := surface.NewBoxQuestion(640, 480, surface.PixelEdges, binding)
	if err != nil {
		t.Fatal(err)
	}
	p := surface.Millionths(900_000)
	return q, surface.BoxAnswer{Rectangle: &surface.PixelBox{Left: 0, Top: 0, Right: 640, Bottom: 480}, Confidence: &p, Binding: binding}
}

func TestBoxQuestionBoundaries(t *testing.T) {
	for _, tc := range []struct {
		name        string
		w, h        int64
		coordinates surface.BoxCoordinates
		binding     surface.BoxBinding
		valid       bool
	}{
		{"one pixel", 1, 1, surface.PixelEdges, surface.BoxBinding{}, true},
		{"maximum", surface.MaxBoxDimension, surface.MaxBoxDimension, surface.PixelEdges, surface.BoxBinding{}, true},
		{"zero width", 0, 1, surface.PixelEdges, surface.BoxBinding{}, false},
		{"zero height", 1, 0, surface.PixelEdges, surface.BoxBinding{}, false},
		{"negative", -1, 1, surface.PixelEdges, surface.BoxBinding{}, false},
		{"negative height", 1, -1, surface.PixelEdges, surface.BoxBinding{}, false},
		{"oversized", surface.MaxBoxDimension + 1, 1, surface.PixelEdges, surface.BoxBinding{}, false},
		{"oversized height", 1, surface.MaxBoxDimension + 1, surface.PixelEdges, surface.BoxBinding{}, false},
		{"overflow scale", math.MaxInt64, math.MaxInt64, surface.PixelEdges, surface.BoxBinding{}, false},
		{"missing convention", 1, 1, "", surface.BoxBinding{}, false},
		{"normalized", 1, 1, "normalized", surface.BoxBinding{}, false},
		{"inclusive", 1, 1, "inclusive_pixels", surface.BoxBinding{}, false},
		{"invalid ID", 1, 1, surface.PixelEdges, surface.BoxBinding{RequestID: "\xff"}, false},
		{"invalid question ID", 1, 1, surface.PixelEdges, surface.BoxBinding{QuestionID: "\xff"}, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			q, err := surface.NewBoxQuestion(tc.w, tc.h, tc.coordinates, tc.binding)
			if (err == nil) != tc.valid {
				t.Fatalf("valid=%v err=%v", tc.valid, err)
			}
			if !tc.valid && q.Select(nil, nil, 0).Reason() != surface.DecisionInvalidQuestion {
				t.Fatal("invalid constructor returned usable question")
			}
		})
	}
	for _, n := range []int{1024, 1025} {
		id := string(make([]byte, n)) // Valid UTF-8, exact bytes; no normalization.
		for _, b := range []surface.BoxBinding{{RequestID: id}, {QuestionID: id}} {
			_, err := surface.NewBoxQuestion(1, 1, surface.PixelEdges, b)
			if (err == nil) != (n == 1024) {
				t.Fatalf("ID length %d: %v", n, err)
			}
		}
	}
}

func TestBoxGeometry(t *testing.T) {
	q, a := boxFixture(t)
	for _, tc := range []struct {
		name  string
		b     surface.PixelBox
		valid bool
	}{
		{"whole", surface.PixelBox{0, 0, 640, 480}, true},
		{"last pixel", surface.PixelBox{639, 479, 640, 480}, true},
		{"first pixel", surface.PixelBox{0, 0, 1, 1}, true},
		{"interior", surface.PixelBox{1, 2, 3, 4}, true},
		{"empty", surface.PixelBox{}, false},
		{"empty width", surface.PixelBox{1, 0, 1, 1}, false},
		{"empty height", surface.PixelBox{0, 1, 1, 1}, false},
		{"reversed x", surface.PixelBox{2, 0, 1, 1}, false},
		{"reversed y", surface.PixelBox{0, 2, 1, 1}, false},
		{"negative x", surface.PixelBox{-1, 0, 1, 1}, false},
		{"negative y", surface.PixelBox{0, -1, 1, 1}, false},
		{"outside x", surface.PixelBox{0, 0, 641, 480}, false},
		{"outside y", surface.PixelBox{0, 0, 640, 481}, false},
		{"huge right", surface.PixelBox{0, 0, math.MaxInt64, 1}, false},
		{"huge bottom", surface.PixelBox{0, 0, 1, math.MaxInt64}, false},
		{"overflow subtraction", surface.PixelBox{math.MinInt64, math.MinInt64, math.MaxInt64, math.MaxInt64}, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			a.Rectangle = &tc.b
			s := q.Select(&a, nil, 900_000)
			b, ok := s.Candidate()
			if ok != tc.valid {
				t.Fatalf("%v: %v", tc.b, s.Reason())
			}
			if ok && b != tc.b {
				t.Fatal("geometry changed")
			}
			if !ok && (b != (surface.PixelBox{}) || s.Reason() != surface.DecisionInvalidAnswer) {
				t.Fatal("refusal exposed geometry")
			}
		})
	}
	max := surface.MaxBoxDimension
	q, _ = surface.NewBoxQuestion(max, max, surface.PixelEdges, surface.BoxBinding{})
	a.Rectangle = &surface.PixelBox{0, 0, max, max}
	if _, ok := q.Select(&a, nil, 0).Candidate(); !ok {
		t.Fatal("maximum image rejected")
	}
}

func TestBoxRoutingRefusals(t *testing.T) {
	for _, tc := range []struct {
		name      string
		mutate    func(*surface.BoxAnswer)
		threshold surface.Millionths
		err       error
		want      surface.DecisionReason
	}{
		{"equality", func(*surface.BoxAnswer) {}, 900_000, nil, surface.DecisionSelected},
		{"low", func(*surface.BoxAnswer) {}, 900_001, nil, surface.DecisionLowConfidence},
		{"zero equality", func(a *surface.BoxAnswer) { *a.Confidence = 0 }, 0, nil, surface.DecisionSelected},
		{"one equality", func(a *surface.BoxAnswer) { *a.Confidence = 1_000_000 }, 1_000_000, nil, surface.DecisionSelected},
		{"negative threshold", func(*surface.BoxAnswer) {}, -1, nil, surface.DecisionInvalidThreshold},
		{"high threshold", func(*surface.BoxAnswer) {}, 1_000_001, nil, surface.DecisionInvalidThreshold},
		{"max threshold", func(*surface.BoxAnswer) {}, math.MaxInt64, nil, surface.DecisionInvalidThreshold},
		{"negative confidence", func(a *surface.BoxAnswer) { *a.Confidence = -1 }, 0, nil, surface.DecisionInvalidAnswer},
		{"high confidence", func(a *surface.BoxAnswer) { *a.Confidence = 1_000_001 }, 0, nil, surface.DecisionInvalidAnswer},
		{"min confidence", func(a *surface.BoxAnswer) { *a.Confidence = math.MinInt64 }, 0, nil, surface.DecisionInvalidAnswer},
		{"max confidence", func(a *surface.BoxAnswer) { *a.Confidence = math.MaxInt64 }, 0, nil, surface.DecisionInvalidAnswer},
		{"missing confidence", func(a *surface.BoxAnswer) { a.Confidence = nil }, 0, nil, surface.DecisionInvalidAnswer},
		{"missing rectangle", func(a *surface.BoxAnswer) { a.Rectangle = nil }, 0, nil, surface.DecisionInvalidAnswer},
		{"wrong request", func(a *surface.BoxAnswer) { a.Binding.RequestID = "other" }, 0, nil, surface.DecisionInvalidAnswer},
		{"wrong question", func(a *surface.BoxAnswer) { a.Binding.QuestionID = "other" }, 0, nil, surface.DecisionInvalidAnswer},
		{"missing request", func(a *surface.BoxAnswer) { a.Binding.RequestID = "" }, 0, nil, surface.DecisionInvalidAnswer},
		{"missing question", func(a *surface.BoxAnswer) { a.Binding.QuestionID = "" }, 0, nil, surface.DecisionInvalidAnswer},
		{"bad UTF8", func(a *surface.BoxAnswer) { a.Binding.RequestID = "\xff" }, 0, nil, surface.DecisionInvalidAnswer},
		{"backend", func(*surface.BoxAnswer) {}, 0, errors.New("offline"), surface.DecisionBackendError},
	} {
		t.Run(tc.name, func(t *testing.T) {
			q, a := boxFixture(t)
			tc.mutate(&a)
			s := q.Select(&a, tc.err, tc.threshold)
			if s.Reason() != tc.want {
				t.Fatalf("got %s want %s", s.Reason(), tc.want)
			}
			b, ok := s.Candidate()
			if ok != (tc.want == surface.DecisionSelected) || (!ok && b != (surface.PixelBox{})) {
				t.Fatal("incorrect exposure")
			}
		})
	}
	q, _ := boxFixture(t)
	if q.Select(nil, nil, 0).Reason() != surface.DecisionInvalidAnswer {
		t.Fatal("missing answer")
	}
	if q.Select(&surface.BoxAnswer{}, nil, 0).Reason() != surface.DecisionInvalidAnswer {
		t.Fatal("empty answer")
	}
	var zero surface.Selection[surface.PixelBox]
	if _, ok := zero.Candidate(); ok {
		t.Fatal("zero selection exposed rectangle")
	}
}

func TestBoxSnapshotAndOptionalBinding(t *testing.T) {
	q, a := boxFixture(t)
	before, rectangle, confidence := a, *a.Rectangle, *a.Confidence
	first := q.Select(&a, nil, 0)
	for i := 0; i < 100; i++ {
		if got := q.Select(&a, nil, 0); !reflect.DeepEqual(got, first) {
			t.Fatal("nondeterministic")
		}
	}
	if a != before || *a.Rectangle != rectangle || *a.Confidence != confidence {
		t.Fatal("mutated inputs")
	}
	*a.Rectangle = surface.PixelBox{}
	*a.Confidence = -1
	if b, ok := first.Candidate(); !ok || b != rectangle {
		t.Fatal("result retained pointers")
	}
	for _, binding := range []surface.BoxBinding{{}, {RequestID: "request-1"}, {QuestionID: "target"}} {
		q, err := surface.NewBoxQuestion(640, 480, surface.PixelEdges, binding)
		if err != nil {
			t.Fatal(err)
		}
		_, a := boxFixture(t)
		if _, ok := q.Select(&a, nil, 0).Candidate(); !ok {
			t.Fatal("optional binding rejected")
		}
	}
}

func FuzzBoxValidation(f *testing.F) {
	f.Add(int64(0), int64(0), int64(640), int64(480), int64(900_000), int64(900_000))
	f.Add(int64(math.MinInt64), int64(0), int64(math.MaxInt64), int64(1), int64(-1), int64(math.MaxInt64))
	f.Fuzz(func(t *testing.T, l, top, r, bottom, p, threshold int64) {
		q, a := boxFixture(t)
		b := surface.PixelBox{Left: l, Top: top, Right: r, Bottom: bottom}
		confidence := surface.Millionths(p)
		a.Rectangle, a.Confidence = &b, &confidence
		got := q.Select(&a, nil, surface.Millionths(threshold))
		want := threshold >= 0 && threshold <= 1_000_000 && p >= 0 && p <= 1_000_000 && p >= threshold && l >= 0 && top >= 0 && l < r && top < bottom && r <= 640 && bottom <= 480
		out, ok := got.Candidate()
		if ok != want || (ok && out != b) || (!ok && out != (surface.PixelBox{})) {
			t.Fatalf("unexpected route: %v %v", b, got.Reason())
		}
		if again := q.Select(&a, nil, surface.Millionths(threshold)); !reflect.DeepEqual(got, again) {
			t.Fatal("nondeterministic")
		}
		if b != (surface.PixelBox{Left: l, Top: top, Right: r, Bottom: bottom}) || confidence != surface.Millionths(p) {
			t.Fatal("mutation")
		}
	})
}

func ExampleBoxQuestion_Select() {
	q, err := surface.NewBoxQuestion(640, 480, surface.PixelEdges, surface.BoxBinding{RequestID: "r1", QuestionID: "target"})
	if err != nil {
		panic(err)
	}
	confidence := surface.Millionths(950_000)
	recorded := surface.BoxAnswer{
		Rectangle:  &surface.PixelBox{Left: 10, Top: 20, Right: 50, Bottom: 60},
		Confidence: &confidence,
		Binding:    surface.BoxBinding{RequestID: "r1", QuestionID: "target"},
	}
	selection := q.Select(&recorded, nil, 900_000)
	if rectangle, ok := selection.Candidate(); ok {
		fmt.Println(rectangle) // A value, not permission to click or crop.
	} else {
		fmt.Println("escalate:", selection.Reason())
	}
	// Output: {10 20 50 60}
}

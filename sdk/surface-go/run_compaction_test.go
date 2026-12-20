package surface_test

import (
	"fmt"
	"math"
	"math/rand"
	"reflect"
	"strings"
	"testing"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

func ExampleSelectRunCut() {
	batches := []surface.RunCompactionBatch{
		{RunID: "old", Seq: 10, Cost: 2},
		{RunID: "new", Seq: 11, Cost: 3},
		{RunID: "new", Seq: 12, Cost: 4},
	}
	cut, err := surface.SelectRunCut(batches, 2, 7)
	fmt.Println(cut, len(batches[cut:]), err)
	// Output: 1 2 <nil>
}

func TestRunCutWholeRunsAndBudgets(t *testing.T) {
	batches := []surface.RunCompactionBatch{
		{RunID: "a", Cost: 2}, {RunID: "a", Cost: 3},
		{RunID: "b", Cost: 4}, {RunID: "b", Cost: 1},
		{RunID: "c", Cost: 3}, {RunID: "c", Cost: 4},
	}
	for _, tc := range []struct {
		name         string
		runs, budget uint64
		want         int
	}{
		{"never split", 3, 10, 4},
		{"newest oversized", 3, 1, 4},
		{"zero budget", 3, 0, 4},
		{"exact budget", 3, 12, 2},
		{"one below budget", 3, 11, 4},
		{"exact all", 3, 17, 0},
		{"one run", 1, math.MaxUint64, 4},
		{"two runs", 2, math.MaxUint64, 2},
		{"all runs", 3, math.MaxUint64, 0},
		{"unbounded runs", math.MaxUint64, math.MaxUint64, 0},
	} {
		t.Run(tc.name, func(t *testing.T) {
			got, err := surface.SelectRunCut(batches, tc.runs, tc.budget)
			if err != nil || got != tc.want {
				t.Fatalf("got (%d, %v), want %d", got, err, tc.want)
			}
		})
	}
	// No noncontiguous packing: don't skip expensive middle run for cheap old one.
	batches = []surface.RunCompactionBatch{{RunID: "a", Cost: 1}, {RunID: "b", Cost: 100}, {RunID: "c", Cost: 1}}
	if cut, err := surface.SelectRunCut(batches, 3, 2); err != nil || cut != 2 {
		t.Fatalf("packing: %d %v", cut, err)
	}
}

func TestRunCutEmptyZeroCostAndOpaqueSeq(t *testing.T) {
	for _, batches := range [][]surface.RunCompactionBatch{nil, {}} {
		if cut, err := surface.SelectRunCut(batches, 1, 0); cut != 0 || err != nil {
			t.Fatalf("empty: %d %v", cut, err)
		}
		if _, err := surface.SelectRunCut(batches, 0, 0); err == nil {
			t.Fatal("accepted zero runs on empty input")
		}
	}
	batches := []surface.RunCompactionBatch{{RunID: "a", Seq: math.MaxUint64}, {RunID: "a", Seq: 0}, {RunID: "b", Seq: 0}}
	for _, tc := range []struct {
		runs uint64
		want int
	}{{1, 2}, {2, 0}} {
		if cut, err := surface.SelectRunCut(batches, tc.runs, 0); cut != tc.want || err != nil {
			t.Fatalf("zero cost/seq: %d %v", cut, err)
		}
	}
	batches = []surface.RunCompactionBatch{{RunID: "only", Cost: math.MaxUint32}, {RunID: "only", Cost: math.MaxUint32}}
	if cut, err := surface.SelectRunCut(batches, 1, 0); cut != 0 || err != nil {
		t.Fatalf("single oversized: %d %v", cut, err)
	}
}

func TestRunCutInvalidAndInterleaved(t *testing.T) {
	for _, id := range []string{"", strings.Repeat("a", 129), strings.Repeat("é", 65), "a\n", "\x00", "\x7f", "\u0085", string([]byte{0xff})} {
		batches := []surface.RunCompactionBatch{{RunID: id}, {RunID: "new"}}
		if cut, err := surface.SelectRunCut(batches, 1, 0); err == nil || cut != 0 {
			t.Fatalf("accepted invalid ID %q: %d %v", id, cut, err)
		}
	}
	for _, id := range []string{strings.Repeat("a", 128), strings.Repeat("é", 64), " ", "你好", "\u200d", "\u2028"} {
		if _, err := surface.SelectRunCut([]surface.RunCompactionBatch{{RunID: id}}, 1, 0); err != nil {
			t.Fatalf("valid ID %q: %v", id, err)
		}
	}
	for _, ids := range [][]string{{"a", "b", "a"}, {"a", "a", "b", "b", "a", "c"}, {"a", "b", "c", "b"}} {
		var batches []surface.RunCompactionBatch
		for _, id := range ids {
			batches = append(batches, surface.RunCompactionBatch{RunID: id})
		}
		if cut, err := surface.SelectRunCut(batches, 1, 0); err == nil || cut != 0 {
			t.Fatalf("accepted interleaved: %d %v", cut, err)
		}
	}
	if _, err := surface.SelectRunCut([]surface.RunCompactionBatch{{RunID: "a"}}, 0, math.MaxUint64); err == nil {
		t.Fatal("accepted zero runs")
	}
}

func TestRunCutLimitsAndWideArithmetic(t *testing.T) {
	batches := make([]surface.RunCompactionBatch, 8192)
	for i := range batches {
		batches[i] = surface.RunCompactionBatch{RunID: fmt.Sprint(i), Cost: math.MaxUint32}
	}
	total := uint64(8192) * math.MaxUint32
	for _, tc := range []struct {
		budget uint64
		want   int
	}{{total, 0}, {total - 1, 1}, {math.MaxUint32, 8191}, {math.MaxUint64, 0}} {
		if cut, err := surface.SelectRunCut(batches, math.MaxUint64, tc.budget); err != nil || cut != tc.want {
			t.Fatalf("wide sum: %d %v want %d", cut, err, tc.want)
		}
	}
	batches = append(batches, surface.RunCompactionBatch{RunID: "extra"})
	if cut, err := surface.SelectRunCut(batches, 1, 0); err == nil || cut != 0 {
		t.Fatalf("accepted over limit: %d %v", cut, err)
	}
}

func TestRunCutInputImmutability(t *testing.T) {
	for _, batches := range [][]surface.RunCompactionBatch{
		{{RunID: "a", Seq: 7, Cost: 3}, {RunID: "b", Seq: 2, Cost: 4}},
		{{RunID: "a"}, {RunID: "b"}, {RunID: "a"}},
		{{RunID: ""}, {RunID: "new"}},
	} {
		before := append([]surface.RunCompactionBatch(nil), batches...)
		for _, runs := range []uint64{0, 1, 2} {
			_, _ = surface.SelectRunCut(batches, runs, 3)
		}
		if !reflect.DeepEqual(batches, before) {
			t.Fatal("caller input changed")
		}
	}
}

// Independently compute the longest admissible suffix, rather than duplicating
// Rust's reverse run-start loop. All generated inputs lie in Rust's domain.
func referenceRunCut(b []surface.RunCompactionBatch, runs, budget uint64) int {
	if len(b) == 0 {
		return 0
	}
	best := len(b) - 1
	for best > 0 && b[best-1].RunID == b[len(b)-1].RunID {
		best--
	}
	for start := 0; start <= best; start++ {
		if start > 0 && b[start-1].RunID == b[start].RunID {
			continue
		}
		var count, cost uint64
		for i := start; i < len(b); i++ {
			cost += uint64(b[i].Cost)
			if i == start || b[i-1].RunID != b[i].RunID {
				count++
			}
		}
		if count <= runs && cost <= budget {
			return start
		}
	}
	return best
}

func TestRunCutRustReferenceParity(t *testing.T) {
	// Rust select_cut semantics: suffix only, positive usize runs, u64 budget,
	// u32 cost, Seq ignored, and newest run exempt from the budget.
	rng := rand.New(rand.NewSource(328))
	for trial := 0; trial < 1000; trial++ {
		var batches []surface.RunCompactionBatch
		groups := rng.Intn(12)
		for g := 0; g < groups; g++ {
			for n := rng.Intn(4) + 1; n > 0; n-- {
				batches = append(batches, surface.RunCompactionBatch{RunID: fmt.Sprint(g), Seq: rng.Uint64(), Cost: rng.Uint32()})
			}
		}
		runs := uint64(rng.Intn(15) + 1)
		budget := rng.Uint64() % (uint64(math.MaxUint32) * 20)
		want := referenceRunCut(batches, runs, budget)
		got, err := surface.SelectRunCut(batches, runs, budget)
		if err != nil || got != want {
			t.Fatalf("trial %d: got %d %v want %d", trial, got, err, want)
		}
		if got > 0 && batches[got-1].RunID == batches[got].RunID {
			t.Fatal("split run")
		}
	}
}

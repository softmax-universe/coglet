package surface

import (
	"encoding/json"
	"errors"
	"math"
	"reflect"
	"strings"
	"testing"
)

func prefixController(t *testing.T) PrefixCompaction {
	t.Helper()
	c, err := NewPrefixCompaction("old α\nKEEP\n", len("old α\n"), 10, 100, 9000)
	if err != nil {
		t.Fatal(err)
	}
	return c
}
func prefixJob(c PrefixCompaction) PrefixSummary {
	return PrefixSummary{Binding: c.Binding(), Text: "digest\n"}
}
func prefixStage(t *testing.T, c *PrefixCompaction, now uint64) {
	t.Helper()
	if err := c.Stage(now, prefixJob(*c)); err != nil {
		t.Fatal(err)
	}
}
func prefixObserve(t *testing.T, c *PrefixCompaction, now, used uint64, want PrefixCompactionDecision) {
	t.Helper()
	got, err := c.Observe(now, PrefixOccupancy{used, 100})
	if err != nil || got != want {
		t.Fatalf("Observe = %v, %v; want %v", got, err, want)
	}
}
func prefixUnchanged(t *testing.T, c PrefixCompaction, before PrefixCompactionSnapshot) {
	t.Helper()
	if !reflect.DeepEqual(c.Snapshot(), before) {
		t.Fatal("refusal mutated snapshot")
	}
}

func TestPrefixCompactionWarmBytesExpiryOnce(t *testing.T) {
	c := prefixController(t)
	original, job := c.Prefix(), prefixJob(c)
	prefixStage(t, &c, 11)
	for _, now := range []uint64{11, 50, 99} {
		prefixObserve(t, &c, now, 89, PrefixCompactionPreserved)
		if c.Prefix() != original {
			t.Fatal("warm bytes changed")
		}
	}
	prefixObserve(t, &c, 100, 89, PrefixCompactionActivated)
	if c.Prefix() != "digest\nKEEP\n" {
		t.Fatal(c.Prefix())
	}
	prefixObserve(t, &c, 100, 89, PrefixCompactionNeedsSummary)
	prefixObserve(t, &c, 101, 100, PrefixCompactionNeedsSummary)
	before := c.Snapshot()
	if err := c.Stage(101, job); !errors.Is(err, ErrPrefixCompactionBinding) {
		t.Fatal(err)
	}
	prefixUnchanged(t, c, before)
	// The caller's volatile tail is assembled separately and remains current.
	if got := c.Prefix() + "new hot tail"; got != "digest\nKEEP\nnew hot tail" {
		t.Fatal(got)
	}
}

func TestPrefixCompactionExactCeilingAndMissingSummary(t *testing.T) {
	for _, trigger := range []struct{ now, used uint64 }{{100, 1}, {10, 90}} {
		c := prefixController(t)
		original := c.Prefix()
		prefixObserve(t, &c, trigger.now, trigger.used, PrefixCompactionNeedsSummary)
		prefixStage(t, &c, trigger.now)
		if c.Prefix() != original {
			t.Fatal("stage activated")
		}
		prefixObserve(t, &c, trigger.now, trigger.used, PrefixCompactionActivated)
	}
	c := prefixController(t)
	prefixStage(t, &c, 10)
	prefixObserve(t, &c, 10, 89, PrefixCompactionPreserved)
	prefixObserve(t, &c, 10, 90, PrefixCompactionActivated)
}

func TestPrefixCompactionWrongBindingAndGeneration(t *testing.T) {
	c := prefixController(t)
	for _, binding := range []PrefixBinding{
		{0, "old β\nKEEP\n", len("old β\n")},
		{0, c.Prefix(), 3},
		{1, c.Prefix(), c.Binding().CutBytes},
	} {
		before := c.Snapshot()
		if err := c.Stage(50, PrefixSummary{binding, "digest"}); !errors.Is(err, ErrPrefixCompactionBinding) {
			t.Fatal(err)
		}
		prefixUnchanged(t, c, before)
	}
	input, err := c.Binding().Input()
	if err != nil || input != "old α\n" {
		t.Fatal(input, err)
	}
	job := PrefixSummary{c.Binding(), input}
	if err := c.Stage(10, job); err != nil {
		t.Fatal(err)
	}
	prefixObserve(t, &c, 100, 1, PrefixCompactionActivated)
	before := c.Snapshot()
	if c.Binding().Generation != 1 {
		t.Fatal("generation not advanced")
	}
	if err := c.Stage(100, job); !errors.Is(err, ErrPrefixCompactionBinding) {
		t.Fatal(err)
	}
	prefixUnchanged(t, c, before)
}

func TestPrefixCompactionAtomicRefusals(t *testing.T) {
	c := prefixController(t)
	prefixStage(t, &c, 20)
	before := c.Snapshot()
	for _, op := range []func() error{
		func() error { _, e := c.Observe(19, PrefixOccupancy{90, 100}); return e },
		func() error { return c.Stage(19, prefixJob(c)) },
		func() error { return c.SetExpiry(19, 500) },
	} {
		if err := op(); !errors.Is(err, ErrPrefixCompactionClock) {
			t.Fatal(err)
		}
		prefixUnchanged(t, c, before)
	}
	for _, occ := range []PrefixOccupancy{{0, 0}, {101, 100}} {
		if _, err := c.Observe(100, occ); err == nil {
			t.Fatal("accepted occupancy")
		}
		prefixUnchanged(t, c, before)
	}
	if err := c.Stage(50, prefixJob(c)); !errors.Is(err, ErrPrefixCompactionStaged) {
		t.Fatal(err)
	}
	prefixUnchanged(t, c, before)
	prefixObserve(t, &c, 20, 90, PrefixCompactionActivated)
}

func TestPrefixCompactionUTF8AndBounds(t *testing.T) {
	for _, cut := range []int{-1, 0, 5, 999} {
		if _, err := NewPrefixCompaction("old α\n", cut, 0, 1, 9000); err == nil {
			t.Fatal(cut)
		}
		if _, err := (PrefixBinding{Prefix: "old α\n", CutBytes: cut}).Input(); err == nil {
			t.Fatal(cut)
		}
	}
	for _, bps := range []uint16{0, 10001} {
		if _, err := NewPrefixCompaction("x", 1, 0, 1, bps); err == nil {
			t.Fatal(bps)
		}
	}
	for _, text := range []string{"\xff", strings.Repeat("x", MaxPrefixCompactionBytes+1)} {
		if _, err := NewPrefixCompaction(text, 1, 0, 1, 9000); err == nil {
			t.Fatal("accepted prefix")
		}
	}
	c := prefixController(t)
	for _, text := range []string{"", " \n\t", "\xff", strings.Repeat("x", MaxPrefixSummaryRunes+1), strings.Repeat("😀", MaxPrefixSummaryBytes/4+1)} {
		before := c.Snapshot()
		if err := c.Stage(50, PrefixSummary{c.Binding(), text}); err == nil {
			t.Fatal("accepted summary")
		}
		prefixUnchanged(t, c, before)
	}
	// Canonical equivalence is not byte equality; no normalization is allowed.
	composed, err := NewPrefixCompaction("é/keep", len("é"), 0, 1, 9000)
	if err != nil {
		t.Fatal(err)
	}
	decomposed, err := NewPrefixCompaction("e\u0301/keep", len("e\u0301"), 0, 1, 9000)
	if err != nil {
		t.Fatal(err)
	}
	before := composed.Snapshot()
	if err := composed.Stage(0, prefixJob(decomposed)); !errors.Is(err, ErrPrefixCompactionBinding) {
		t.Fatal(err)
	}
	prefixUnchanged(t, composed, before)
	if err := decomposed.Stage(0, PrefixSummary{decomposed.Binding(), "😀"}); err != nil {
		t.Fatal(err)
	}
	prefixObserve(t, &decomposed, 1, 0, PrefixCompactionActivated)
	if decomposed.Prefix() != "😀/keep" || decomposed.Binding().CutBytes != 4 {
		t.Fatal(decomposed.Snapshot())
	}
}

func TestPrefixCompactionMaxIntegersAndAllocation(t *testing.T) {
	c, err := NewPrefixCompaction(strings.Repeat("x", MaxPrefixCompactionBytes), 1, 0, math.MaxUint64, 10000)
	if err != nil {
		t.Fatal(err)
	}
	before := c.Snapshot()
	if err := c.Stage(0, PrefixSummary{c.Binding(), "xx"}); err == nil {
		t.Fatal("accepted oversized result")
	}
	prefixUnchanged(t, c, before)
	if err := c.Stage(0, PrefixSummary{c.Binding(), "y"}); err != nil {
		t.Fatal(err)
	}
	for _, v := range []struct {
		used uint64
		want PrefixCompactionDecision
	}{{math.MaxUint64 - 1, PrefixCompactionPreserved}, {math.MaxUint64, PrefixCompactionActivated}} {
		got, err := c.Observe(0, PrefixOccupancy{v.used, math.MaxUint64})
		if err != nil || got != v.want {
			t.Fatal(got, err)
		}
	}
	if len(c.Prefix()) != MaxPrefixCompactionBytes {
		t.Fatal("wrong size")
	}
	// An exact non-integral fraction also compares without float rounding.
	c, err = NewPrefixCompaction("x", 1, 0, math.MaxUint64, 3333)
	if err != nil {
		t.Fatal(err)
	}
	prefixStage(t, &c, 0)
	got, err := c.Observe(0, PrefixOccupancy{3333, 10000})
	if err != nil || got != PrefixCompactionActivated {
		t.Fatal(got, err)
	}
}

func TestPrefixCompactionExpiryUpdateAndRestart(t *testing.T) {
	c := prefixController(t)
	prefixStage(t, &c, 10)
	if err := c.SetExpiry(90, 200); err != nil {
		t.Fatal(err)
	}
	prefixObserve(t, &c, 100, 89, PrefixCompactionPreserved)
	replayed := c
	for _, now := range []uint64{199, 200, 201} {
		encoded, err := json.Marshal(replayed.Snapshot())
		if err != nil {
			t.Fatal(err)
		}
		var s PrefixCompactionSnapshot
		if err := json.Unmarshal(encoded, &s); err != nil {
			t.Fatal(err)
		}
		replayed, err = RestorePrefixCompaction(s)
		if err != nil {
			t.Fatal(err)
		}
		a, ea := c.Observe(now, PrefixOccupancy{89, 100})
		b, eb := replayed.Observe(now, PrefixOccupancy{89, 100})
		if a != b || ea != eb || !reflect.DeepEqual(c.Snapshot(), replayed.Snapshot()) {
			t.Fatal("replay diverged")
		}
		if now == 200 && a != PrefixCompactionActivated {
			t.Fatal(a)
		}
	}
	// Returned pointers and restore inputs do not alias live state.
	c = prefixController(t)
	prefixStage(t, &c, 10)
	s := c.Snapshot()
	restored, err := RestorePrefixCompaction(s)
	if err != nil {
		t.Fatal(err)
	}
	s.Staged.Text = "mutated"
	if c.Snapshot().Staged.Text != "digest\n" || restored.Snapshot().Staged.Text != "digest\n" {
		t.Fatal("aliased job")
	}
	copy := c
	prefixObserve(t, &copy, 100, 0, PrefixCompactionActivated)
	if c.Prefix() != "old α\nKEEP\n" {
		t.Fatal("copy mutated original")
	}
}

func TestPrefixCompactionCorruptSnapshots(t *testing.T) {
	c := prefixController(t)
	prefixStage(t, &c, 11)
	for _, corrupt := range []func(*PrefixCompactionSnapshot){
		func(s *PrefixCompactionSnapshot) { s.Version = 0 },
		func(s *PrefixCompactionSnapshot) { s.CutBytes = 999 },
		func(s *PrefixCompactionSnapshot) { s.CutBytes = 5 },
		func(s *PrefixCompactionSnapshot) { s.SourceCutBytes = 0 },
		func(s *PrefixCompactionSnapshot) { s.SourcePrefix = "\xff" },
		func(s *PrefixCompactionSnapshot) { s.Prefix = strings.Repeat("x", MaxPrefixCompactionBytes+1) },
		func(s *PrefixCompactionSnapshot) { s.HardCeilingBPS = 0 },
		func(s *PrefixCompactionSnapshot) { s.HardCeilingBPS = 10001 },
		func(s *PrefixCompactionSnapshot) {
			s.Generation = math.MaxUint64
			s.Staged.Binding.Generation = math.MaxUint64
		},
		func(s *PrefixCompactionSnapshot) { s.Staged.Binding.CutBytes = 3 },
		func(s *PrefixCompactionSnapshot) { s.Staged.Binding.Generation++ },
		func(s *PrefixCompactionSnapshot) { s.Staged.Binding.Prefix = "different" },
		func(s *PrefixCompactionSnapshot) { s.Staged.Text = "" },
		func(s *PrefixCompactionSnapshot) { s.Staged.Text = "\xff" },
		func(s *PrefixCompactionSnapshot) { s.Prefix = "new α\nKEEP\n"; s.Staged = nil },
		func(s *PrefixCompactionSnapshot) {
			s.Generation = 1
			s.Prefix = "digest\nLOST\n"
			s.CutBytes = len("digest\n")
			s.Staged = nil
		},
		func(s *PrefixCompactionSnapshot) {
			s.Generation = 1
			s.Prefix = " \nKEEP\n"
			s.CutBytes = 2
			s.Staged = nil
		},
	} {
		s := c.Snapshot()
		corrupt(&s)
		got, err := RestorePrefixCompaction(s)
		if err == nil || got != (PrefixCompaction{}) {
			t.Fatalf("accepted corrupt snapshot: %+v", s)
		}
	}
	var zero PrefixCompaction
	if err := zero.Stage(0, PrefixSummary{}); err == nil {
		t.Fatal("zero controller accepted")
	}
	if _, err := zero.Observe(0, PrefixOccupancy{0, 1}); err == nil {
		t.Fatal("zero controller accepted")
	}
	if err := zero.SetExpiry(0, 1); err == nil {
		t.Fatal("zero controller accepted")
	}
}

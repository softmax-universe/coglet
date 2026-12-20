package surface

import (
	"math"
	"reflect"
	"testing"
)

func TestRetentionZeroAndHalfLife(t *testing.T) {
	for _, stability := range []float64{math.SmallestNonzeroFloat64, 1, 4, 17, math.MaxFloat64} {
		r, err := RetentionDecay(0, stability)
		if err != nil || r != 1 {
			t.Fatalf("zero: %g %v", r, err)
		}
	}
	for _, stability := range []float64{1, 4, 17} {
		r, err := RetentionDecay(243.0/19*stability, stability)
		if err != nil || math.Abs(r-.5) > 1e-15 {
			t.Fatalf("half life: %g %v", r, err)
		}
	}
	r, err := RetentionDecay(math.SmallestNonzeroFloat64, math.SmallestNonzeroFloat64)
	if err != nil || math.Abs(r-.9) > 1e-15 {
		t.Fatalf("subnormal: %g %v", r, err)
	}
	// Compare the existing integer curve without copying its arithmetic.
	for day := 0; day <= 100; day++ {
		r, err := RetentionDecay(float64(day), 4)
		ppm := RecallChancePPM(uint64(day)*RecallDayMS, 4*RecallDayMS)
		if err != nil || math.Abs(r-float64(ppm)/float64(RecallPPM)) > 1.00001e-6 {
			t.Fatalf("curve day %d: %g %d %v", day, r, ppm, err)
		}
	}
	records, err := InitializeRetention([]RetentionSeed{{"episode", RetentionEpisode, 2, false}, {"fact", RetentionFact, 2, false}}, 3)
	if err != nil || records[0].Stability != 2 || records[1].Stability != 8 || records[0].LastUsed != 3 {
		t.Fatalf("initialization: %v %v", records, err)
	}
}

func TestRetentionUseImprovesStability(t *testing.T) {
	records, _ := InitializeRetention([]RetentionSeed{{"episode", RetentionEpisode, 1, false}}, 0)
	before := append([]RetentionRecord{}, records...)
	next, err := UseRetention(records, []string{"episode"}, 243.0/19)
	if err != nil || math.Abs(next[0].Stability-8.5) > 1e-14 || next[0].LastUsed != 243.0/19 {
		t.Fatalf("reuse: %v %v", next, err)
	}
	if !reflect.DeepEqual(records, before) {
		t.Fatal("input mutated")
	}
	old, _ := RetentionDecay(7, records[0].Stability)
	fresh, _ := RetentionDecay(7, next[0].Stability)
	if fresh <= old {
		t.Fatal("reuse did not improve retention")
	}
	same, err := UseRetention(next, []string{"episode"}, next[0].LastUsed)
	if err != nil || !reflect.DeepEqual(same, next) {
		t.Fatal("same-time use changed stability")
	}
	for day := 7.; day <= 70; day += 7 {
		records, err = UseRetention(records, []string{"episode"}, day)
		if err != nil {
			t.Fatal(err)
		}
	}
	weekly, _ := RetentionDecay(7, records[0].Stability)
	if weekly < .75 {
		t.Fatalf("weekly reuse retention %g", weekly)
	}
}

func TestPinnedNeverSwept(t *testing.T) {
	records := []RetentionRecord{{"pinned", 0, 1, true}}
	ids, err := SweepRetention(records, 1e10, 1)
	if err != nil || len(ids) != 0 {
		t.Fatalf("pinned sweep: %v %v", ids, err)
	}
	next, err := UseRetention(records, []string{"pinned"}, 1e10)
	if err != nil || next[0].Stability != 1 || next[0].LastUsed != 1e10 {
		t.Fatalf("pinned use: %v %v", next, err)
	}
	// Pinned records do not excuse malformed state.
	records[0].Stability = 0
	if ids, err = SweepRetention(records, 1e10, 0); err == nil || ids != nil {
		t.Fatal("invalid pinned accepted")
	}
}

func TestSweepThresholdAndBounds(t *testing.T) {
	// At elapsed 81 and stability 19/15, retention is exactly .25.
	records := []RetentionRecord{{"z", 0, 1, false}, {"edge", 0, 19.0 / 15, false}, {"a", 0, 1, false}, {"live", 81, 1, false}}
	before := append([]RetentionRecord{}, records...)
	for _, tc := range []struct {
		limit int
		want  []string
	}{{0, []string{}}, {1, []string{"a"}}, {2, []string{"a", "z"}}, {MaxRetentionRecords, []string{"a", "z"}}} {
		got, err := SweepRetention(records, 81, tc.limit)
		if err != nil || !reflect.DeepEqual(got, tc.want) {
			t.Fatalf("limit %d: %v %v", tc.limit, got, err)
		}
	}
	if !reflect.DeepEqual(records, before) {
		t.Fatal("sweep deleted/modified state")
	}
	records[1].Stability *= 1 - 1e-12 // far enough below to survive float rounding
	got, err := SweepRetention(records, 81, MaxRetentionRecords)
	if err != nil || !reflect.DeepEqual(got, []string{"a", "edge", "z"}) {
		t.Fatalf("below threshold: %v %v", got, err)
	}
	seeds := make([]RetentionSeed, MaxRetentionRecords)
	for i := range seeds {
		seeds[i] = RetentionSeed{ID: string(rune(0x1000 + i)), Kind: RetentionEpisode, Weight: 1}
	}
	full, err := InitializeRetention(seeds, 0)
	if err != nil || len(full) != MaxRetentionRecords {
		t.Fatal("exact capacity refused", err)
	}
	ids, err := SweepRetention(full, 100, MaxRetentionRecords)
	if err != nil || len(ids) != MaxRetentionRecords {
		t.Fatal("exact sweep capacity", err)
	}
}

func TestRetentionRefusalIsAtomic(t *testing.T) {
	valid := []RetentionRecord{{"a", 0, 1, false}, {"b", 0, 2, false}}
	badTimes := []float64{-1, math.NaN(), math.Inf(1), math.Inf(-1)}
	for _, now := range badTimes {
		if x, e := InitializeRetention(nil, now); e == nil || x != nil {
			t.Fatal("bad initialization time")
		}
		if x, e := UseRetention(valid, []string{"a"}, now); e == nil || x != nil {
			t.Fatal("bad use time")
		}
		if x, e := SweepRetention(valid, now, 0); e == nil || x != nil {
			t.Fatal("bad sweep time")
		}
	}
	for _, weight := range []float64{0, -1, math.NaN(), math.Inf(1), math.MaxFloat64} {
		seeds := []RetentionSeed{{"a", RetentionEpisode, 1, false}, {"b", RetentionFact, weight, true}}
		before := append([]RetentionSeed{}, seeds...)
		if x, e := InitializeRetention(seeds, 0); e == nil || x != nil {
			t.Fatal("bad weight accepted")
		}
		if !reflect.DeepEqual(seeds[:1], before[:1]) || math.Float64bits(seeds[1].Weight) != math.Float64bits(before[1].Weight) {
			t.Fatal("seed mutated")
		}
	}
	for _, seeds := range [][]RetentionSeed{
		{{"a", RetentionEpisode, 1, false}, {"a", RetentionFact, 1, false}},
		{{"", RetentionEpisode, 1, false}}, {{"a", "unknown", 1, false}},
		make([]RetentionSeed, MaxRetentionRecords+1),
	} {
		if x, e := InitializeRetention(seeds, 0); e == nil || x != nil {
			t.Fatal("invalid seeds accepted")
		}
	}
	for _, ids := range [][]string{{"a", "a"}, {"a", "missing"}, make([]string, MaxRetentionRecords+1)} {
		before := append([]RetentionRecord{}, valid...)
		if x, e := UseRetention(valid, ids, 1); e == nil || x != nil {
			t.Fatal("invalid IDs accepted")
		}
		if !reflect.DeepEqual(valid, before) {
			t.Fatal("partial use published")
		}
	}
	invalid := []RetentionRecord{
		{"a", 0, 0, false}, {"a", 0, -1, false}, {"a", 0, math.NaN(), false}, {"a", 0, math.Inf(1), false},
		{"a", math.NaN(), 1, true}, {"a", -1, 1, true}, {"a", 2, 1, true}, {"a", math.Inf(1), 1, true},
		{"", 0, 1, false}, {"a\n", 0, 1, false}, {"b", 0, 1, false},
		{"a", 0, math.SmallestNonzeroFloat64, true}, // decay ratio overflow is refused even pinned
	}
	for _, bad := range invalid {
		records := []RetentionRecord{{"b", 0, 1, false}, bad}
		before := append([]RetentionRecord{}, records...)
		if x, e := UseRetention(records, []string{"b"}, 1); e == nil || x != nil {
			t.Fatalf("invalid record accepted: %v", bad)
		}
		if x, e := SweepRetention(records, 1, 0); e == nil || x != nil {
			t.Fatalf("invalid sweep accepted: %v", bad)
		}
		for i := range records {
			if records[i].ID != before[i].ID || math.Float64bits(records[i].Stability) != math.Float64bits(before[i].Stability) || math.Float64bits(records[i].LastUsed) != math.Float64bits(before[i].LastUsed) {
				t.Fatal("record mutated")
			}
		}
	}
	overflow := []RetentionRecord{{"a", 0, 1, false}, {"b", 0, math.MaxFloat64, false}}
	if x, e := UseRetention(overflow, []string{"a", "b"}, math.MaxFloat64); e == nil || x != nil {
		t.Fatal("growth overflow accepted")
	}
	if overflow[0].LastUsed != 0 || overflow[1].Stability != math.MaxFloat64 {
		t.Fatal("overflow mutated state")
	}
	for _, limit := range []int{-1, MaxRetentionRecords + 1} {
		if x, e := SweepRetention(valid, 1, limit); e == nil || x != nil {
			t.Fatal("invalid limit accepted")
		}
	}
	large := make([]RetentionRecord, MaxRetentionRecords+1)
	if x, e := UseRetention(large, nil, 0); e == nil || x != nil {
		t.Fatal("oversized use accepted")
	}
	if x, e := SweepRetention(large, 0, 0); e == nil || x != nil {
		t.Fatal("oversized sweep accepted")
	}
	for _, tc := range [][2]float64{{-1, 1}, {math.NaN(), 1}, {math.Inf(1), 1}, {0, 0}, {1, -1}, {1, math.Inf(1)}, {1, math.NaN()}, {math.MaxFloat64, math.SmallestNonzeroFloat64}} {
		if _, e := RetentionDecay(tc[0], tc[1]); e == nil {
			t.Fatal("invalid decay accepted")
		}
	}
}

package surface

import (
	"encoding/json"
	"fmt"
	"reflect"
	"strings"
	"testing"
)

func reinforcementInitial(id string, kind RecallMemoryKind, weight uint32) RecallInitialRecord {
	return RecallInitialRecord{ID: id, Text: "weekly owner review", Tags: []string{"owner"}, Kind: kind, WeightPermille: weight}
}

func reinforcementStart(t *testing.T) *RecallReinforcementSnapshot {
	t.Helper()
	s, err := InitializeRecallReinforcement([]RecallInitialRecord{reinforcementInitial("ep", RecallEpisode, 1000)}, 0)
	if err != nil {
		t.Fatal(err)
	}
	return s
}

func TestRecallReinforcementEpisodeFactInitialization(t *testing.T) {
	for _, tc := range []struct {
		kind      RecallMemoryKind
		weight    uint32
		stability uint64
	}{
		{RecallEpisode, 1000, RecallDayMS}, {RecallFact, 1000, 4 * RecallDayMS},
		{RecallEpisode, 1, 86400}, {RecallFact, 500, 2 * RecallDayMS},
		{RecallFact, 100000, 400 * RecallDayMS},
	} {
		input := []RecallInitialRecord{reinforcementInitial("m", tc.kind, tc.weight)}
		input[0].Pinned = true
		s, err := InitializeRecallReinforcement(input, 17)
		if err != nil {
			t.Fatal(err)
		}
		r := s.Records[0]
		if s.ClockMS != 17 || r.CreatedMS != 17 || r.Record.LastUsedMS != 17 || r.Uses != 0 || r.Kind != tc.kind || r.Record.StabilityMS != tc.stability || !r.Record.Pinned {
			t.Fatalf("bad initial state: %+v", r)
		}
		r.Record.Tags[0] = "output mutation"
		if input[0].Tags[0] != "owner" {
			t.Fatal("initializer aliases input")
		}
	}
	for _, weight := range []uint32{0, 100001, ^uint32(0)} {
		s, err := InitializeRecallReinforcement([]RecallInitialRecord{reinforcementInitial("m", RecallEpisode, weight)}, 0)
		if err == nil || s != nil {
			t.Fatal("invalid weight accepted")
		}
	}
}

func TestRecallReinforcementRustGrowthVectors(t *testing.T) {
	// Hand-checked integer Rust formula: isqrt(81*s*10^12/(81*s+19*t)),
	// then floor(s*(10^6+15*(10^6-chance))/10^6), not float rounding.
	for _, v := range []struct {
		s, now        uint64
		forget        uint32
		chance, grown uint64
	}{
		{RecallDayMS, 0, 1000, 1000000, 86400000},
		{RecallDayMS, RecallDayMS, 1000, 900000, 216000000},
		{RecallDayMS, 7 * RecallDayMS, 1000, 615227, 585065808},
		{RecallDayMS, 10 * RecallDayMS, 1000, 546711, 673862544},
		{4 * RecallDayMS, 10 * RecallDayMS, 1000, 793945, 1413789120},
		{RecallDayMS, 10 * RecallDayMS, 500, 678400, 503193600},
		{RecallDayMS, 10 * RecallDayMS, 0, 1000000, 86400000},
		{1, ^uint64(0), 1000000, 0, 16},
		{MaxRecallStabilityMS, ^uint64(0), 1000, 269, MaxRecallStabilityMS},
	} {
		s := reinforcementStart(t)
		s.Records[0].Record.StabilityMS = v.s
		if c := RecallChancePPM(recallElapsed(v.now, v.forget), v.s); c != v.chance {
			t.Fatalf("chance got %d want %d", c, v.chance)
		}
		n, err := TouchRecall(*s, []string{"ep"}, v.now, v.forget)
		if err != nil {
			t.Fatal(err)
		}
		if r := n.Records[0]; r.Record.StabilityMS != v.grown || r.Record.LastUsedMS != v.now || r.Uses != 1 || n.ClockMS != v.now {
			t.Fatalf("growth got %+v want %d", r, v.grown)
		}
		if s.Records[0].Uses != 0 || s.Records[0].Record.StabilityMS != v.s {
			t.Fatal("touch mutated input")
		}
	}
}

func TestRecallReinforcementWeeklyReuse(t *testing.T) {
	s := reinforcementStart(t)
	for week := uint64(1); week <= 12; week++ {
		now := week * 7 * RecallDayMS
		r := s.Records[0].Record
		if week > 2 && RecallChancePPM(now-r.LastUsedMS, r.StabilityMS) <= 750000 {
			t.Fatalf("week %d", week)
		}
		var err error
		s, err = TouchRecall(*s, []string{"ep"}, now, 1000)
		if err != nil {
			t.Fatal(err)
		}
	}
	r := s.Records[0]
	if RecallChancePPM(14*RecallDayMS, r.Record.StabilityMS) <= 750000 || r.Uses != 12 {
		t.Fatal("weekly reuse failed")
	}
	if RecallChancePPM(98*RecallDayMS, RecallDayMS) >= 250000 {
		t.Fatal("unused baseline")
	}
	// Rust's separate eight-week/90-day-gap vector.
	s = reinforcementStart(t)
	for week := uint64(1); week <= 8; week++ {
		s, _ = TouchRecall(*s, []string{"ep"}, week*7*RecallDayMS, 1000)
	}
	if RecallChancePPM(90*RecallDayMS, s.Records[0].Record.StabilityMS) <= 750000 {
		t.Fatal("long gap")
	}
}

func TestRecallReinforcementPinnedAndSaturation(t *testing.T) {
	s := reinforcementStart(t)
	s.Records[0].Record.Pinned = true
	s.Records[0].Uses = ^uint32(0)
	n, err := TouchRecall(*s, []string{"ep"}, ^uint64(0), 1000000)
	if err != nil {
		t.Fatal(err)
	}
	if r := n.Records[0]; r.Record.StabilityMS != RecallDayMS || r.Uses != ^uint32(0) || r.Record.LastUsedMS != ^uint64(0) {
		t.Fatal("pinned/saturation", r)
	}
	s.Records[0].Record.Pinned = false
	s.Records[0].Record.StabilityMS = MaxRecallStabilityMS
	s.Records[0].Uses = ^uint32(0) - 1
	n, err = TouchRecall(*s, []string{"ep"}, ^uint64(0), 1000)
	if err != nil || n.Records[0].Record.StabilityMS != MaxRecallStabilityMS || n.Records[0].Uses != ^uint32(0) {
		t.Fatal("ceiling", err)
	}
	n, err = TouchRecall(*n, []string{"ep"}, ^uint64(0), 1000)
	if err != nil || n.Records[0].Uses != ^uint32(0) {
		t.Fatal("use wrap", err)
	}
}

func TestRecallReinforcementBatchRefusalIsAtomic(t *testing.T) {
	type refusal struct {
		name   string
		change func(*RecallReinforcementSnapshot)
		ids    []string
		now    uint64
		forget uint32
	}
	cases := []refusal{
		{name: "unknown after valid", ids: []string{"ep", "missing"}},
		{name: "duplicate touch", ids: []string{"ep", "ep"}},
		{name: "empty ID", ids: []string{""}},
		{name: "control ID", ids: []string{"\u0085"}},
		{name: "bad UTF8 ID", ids: []string{string([]byte{255})}},
		{name: "long ID", ids: []string{strings.Repeat("a", 129)}},
		{name: "touch limit", ids: make([]string, 2049)},
		{name: "config", forget: 1000001},
		{name: "clock regression", change: func(s *RecallReinforcementSnapshot) { s.ClockMS = 2 }, now: 1},
		{name: "future last use", change: func(s *RecallReinforcementSnapshot) { s.Records[0].Record.LastUsedMS = 1 }},
		{name: "creation after use", change: func(s *RecallReinforcementSnapshot) { s.Records[0].CreatedMS = 1 }},
		{name: "zero stability", change: func(s *RecallReinforcementSnapshot) { s.Records[0].Record.StabilityMS = 0 }},
		{name: "over ceiling", change: func(s *RecallReinforcementSnapshot) { s.Records[0].Record.StabilityMS = MaxRecallStabilityMS + 1 }},
		{name: "kind", change: func(s *RecallReinforcementSnapshot) { s.Records[0].Kind = "bad" }},
		{name: "duplicate record", change: func(s *RecallReinforcementSnapshot) { s.Records = append(s.Records, s.Records[0]) }},
		{name: "bad record ID", change: func(s *RecallReinforcementSnapshot) { s.Records[0].Record.ID = "\n" }},
		{name: "text", change: func(s *RecallReinforcementSnapshot) { s.Records[0].Record.Text = "" }},
		{name: "UTF8 text", change: func(s *RecallReinforcementSnapshot) { s.Records[0].Record.Text = string([]byte{255}) }},
		{name: "long text", change: func(s *RecallReinforcementSnapshot) { s.Records[0].Record.Text = strings.Repeat("x", 2049) }},
		{name: "weight", change: func(s *RecallReinforcementSnapshot) { s.Records[0].Record.WeightPermille = 0 }},
		{name: "tags", change: func(s *RecallReinforcementSnapshot) { s.Records[0].Record.Tags = []string{"a b c d e f g h i"} }},
		{name: "tag bytes", change: func(s *RecallReinforcementSnapshot) { s.Records[0].Record.Tags = []string{strings.Repeat("a", 129)} }},
		{name: "record limit", change: func(s *RecallReinforcementSnapshot) { s.Records = make([]RecallReinforcementRecord, 2049) }},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			s := reinforcementStart(t)
			if tc.change != nil {
				tc.change(s)
			}
			before, _ := json.Marshal(s)
			idsBefore := append([]string(nil), tc.ids...)
			n, err := TouchRecall(*s, tc.ids, tc.now, tc.forget)
			after, _ := json.Marshal(s)
			if err == nil || n != nil || string(before) != string(after) || !reflect.DeepEqual(idsBefore, tc.ids) {
				t.Fatal("non-atomic refusal", err)
			}
		})
	}
	// All initial inputs, including late malformed rows, are validated transactionally.
	good := reinforcementInitial("ok", RecallEpisode, 1000)
	for _, bad := range []RecallInitialRecord{good, reinforcementInitial("bad", "no", 1000), reinforcementInitial("\n", RecallFact, 1000), {ID: "late", Kind: RecallFact, WeightPermille: 1000}} {
		in := []RecallInitialRecord{good, bad}
		before, _ := json.Marshal(in)
		n, err := InitializeRecallReinforcement(in, 0)
		after, _ := json.Marshal(in)
		if err == nil || n != nil || string(before) != string(after) {
			t.Fatal("initializer refusal", err)
		}
	}
	in := make([]RecallInitialRecord, MaxRecallRecords)
	ids := make([]string, len(in))
	for i := range in {
		ids[i] = fmt.Sprintf("m%04d", i)
		in[i] = reinforcementInitial(ids[i], RecallEpisode, 1000)
	}
	s, err := InitializeRecallReinforcement(in, 0)
	if err != nil {
		t.Fatal(err)
	}
	n, err := TouchRecall(*s, ids, RecallDayMS, 1000)
	if err != nil || len(n.Records) != 2048 || n.Records[2047].Uses != 1 {
		t.Fatal("exact bound", err)
	}
	if n, err := InitializeRecallReinforcement(append(in, good), 0); err == nil || n != nil {
		t.Fatal("initializer bound")
	}
	empty, err := TouchRecall(*s, nil, 10, 1000)
	if err != nil || empty.ClockMS != 10 {
		t.Fatal("empty clock", err)
	}
	if n, err := TouchRecall(*empty, nil, 9, 1000); err == nil || n != nil {
		t.Fatal("empty regression")
	}
	empty.Records[0].Record.Tags[0] = "changed"
	if s.Records[0].Record.Tags[0] != "owner" {
		t.Fatal("untouched row aliases")
	}
}

func TestRecallReinforcementInitializationBoundsBeforeClone(t *testing.T) {
	// Input may share an oversized slice. Refusal must not copy that slice for
	// every row before noticing the invalid count. Compare allocated bytes,
	// not wall time, so the regression is independent of host speed.
	allocated := func(tagCount int) int64 {
		tags := make([]string, tagCount)
		in := make([]RecallInitialRecord, 64)
		for i := range in {
			in[i] = reinforcementInitial(fmt.Sprintf("m%d", i), RecallEpisode, 1000)
			in[i].Tags = tags
		}
		result := testing.Benchmark(func(b *testing.B) {
			for i := 0; i < b.N; i++ {
				n, err := InitializeRecallReinforcement(in, 0)
				if n != nil || err == nil {
					b.Fatal("oversized tags accepted")
				}
			}
		})
		return result.AllocedBytesPerOp()
	}
	small, large := allocated(9), allocated(4096)
	if large > small*2 {
		t.Fatalf("refusal copied unbounded tags: small=%d large=%d bytes/op", small, large)
	}
}

func TestRecallReinforcementOfflineSelectionReplay(t *testing.T) {
	s := reinforcementStart(t)
	q := RecallQuery{Text: "owner review", Limit: 8, ForgetfulnessPermille: 1000, Seed: 42}
	before, _ := json.Marshal(s)
	records := []RecallRecord{s.Records[0].Record}
	first, err := SelectRecall(records, q, 0)
	if err != nil || len(first) != 1 {
		t.Fatal("selection", err)
	}
	again, err := SelectRecall(records, q, 0)
	after, _ := json.Marshal(s)
	if err != nil || !reflect.DeepEqual(first, again) || string(before) != string(after) || s.Records[0].Uses != 0 {
		t.Fatal("selection counted as use")
	}
	ids := []string{first[0].ID}
	touched, err := TouchRecall(*s, ids, 10*RecallDayMS, 1000)
	if err != nil {
		t.Fatal(err)
	}
	wire, err := json.Marshal(touched)
	if err != nil {
		t.Fatal(err)
	}
	var replay RecallReinforcementSnapshot
	if err = json.Unmarshal(wire, &replay); err != nil {
		t.Fatal(err)
	}
	a, err := TouchRecall(*touched, ids, 17*RecallDayMS, 500)
	if err != nil {
		t.Fatal(err)
	}
	b, err := TouchRecall(replay, ids, 17*RecallDayMS, 500)
	if err != nil || !reflect.DeepEqual(a, b) {
		t.Fatal("offline replay", err)
	}
	hitsA, err := SelectRecall([]RecallRecord{a.Records[0].Record}, q, 20*RecallDayMS)
	if err != nil {
		t.Fatal(err)
	}
	hitsB, err := SelectRecall([]RecallRecord{b.Records[0].Record}, q, 20*RecallDayMS)
	if err != nil || !reflect.DeepEqual(hitsA, hitsB) || len(hitsA) != 1 || a.Records[0].Uses != 2 {
		t.Fatal("selection composition", err)
	}
	a.Records[0].Record.Tags[0] = "new"
	if touched.Records[0].Record.Tags[0] != "owner" {
		t.Fatal("touched row aliases")
	}
}

func ExampleTouchRecall() {
	snapshot, _ := InitializeRecallReinforcement([]RecallInitialRecord{{ID: "meeting", Text: "owner review", Kind: RecallEpisode, WeightPermille: 1000}}, 0)
	hits, _ := SelectRecall([]RecallRecord{snapshot.Records[0].Record}, RecallQuery{Text: "review", Limit: 1}, 0)
	// Selecting is not use. The caller explicitly chooses which hits were used.
	next, _ := TouchRecall(*snapshot, []string{hits[0].ID}, 10*RecallDayMS, 1000)
	fmt.Println(snapshot.Records[0].Uses, next.Records[0].Uses, next.Records[0].Record.StabilityMS)
	// Output: 0 1 673862544
}

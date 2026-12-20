package surface

import (
	"math"
	"reflect"
	"strings"
	"testing"
)

func unbiddenRecords() []RecallRecord {
	return []RecallRecord{
		{ID: "b", Text: "red door", WeightPermille: 1000, Pinned: true},
		{ID: "a", Text: "red door", WeightPermille: 1000, Pinned: true},
		{ID: "c", Text: "door", WeightPermille: 1000, Pinned: true},
	}
}
func unbiddenQuery() RecallQuery {
	return RecallQuery{Text: "red door", Limit: 1, ForgetfulnessPermille: 1000, Seed: 7}
}
func previewUnbidden(t *testing.T, records []RecallRecord, now, cooldown uint64, state UnbiddenRecallState) *UnbiddenRecallPreview {
	t.Helper()
	p, err := UnbiddenRecall(records, unbiddenQuery(), now, cooldown, state)
	if err != nil {
		t.Fatal(err)
	}
	if p == nil {
		t.Fatal("missing preview")
	}
	return p
}

func TestUnbiddenSelectsAtMostOne(t *testing.T) {
	records := unbiddenRecords()
	state := UnbiddenRecallState{}
	p := previewUnbidden(t, records, 10, 100, state)
	if p.Record().ID != "a" || p.Record().Score != 2000 {
		t.Fatal(p.Record())
	}
	if !reflect.DeepEqual(state, UnbiddenRecallState{}) {
		t.Fatal("preview mutated state")
	}
	if err := p.Commit(&state); err != nil {
		t.Fatal(err)
	}
	// Exclusion precedes ranking, not merely filtering the first selected hit.
	if got := previewUnbidden(t, records, 10, 100, state).Record().ID; got != "b" {
		t.Fatal(got)
	}
	if len(state.Entries) != 1 {
		t.Fatal(state)
	}
	records[1].Text = "changed"
	if p.Record().Text != "red door" {
		t.Fatal("aliased record")
	}
}

func TestUnbiddenExactCooldownBoundary(t *testing.T) {
	records := unbiddenRecords()[1:2]
	state := UnbiddenRecallState{}
	p := previewUnbidden(t, records, 10, 100, state)
	if err := p.Commit(&state); err != nil {
		t.Fatal(err)
	}
	for _, now := range []uint64{10, 109} {
		got, err := UnbiddenRecall(records, unbiddenQuery(), now, 100, state)
		if err != nil || got != nil {
			t.Fatalf("%d: %v %v", now, got, err)
		}
	}
	p = previewUnbidden(t, records, 110, 100, state)
	if err := p.Commit(&state); err != nil {
		t.Fatal(err)
	}
	if state.Entries[0].UntilMS != 210 || state.Revision != 2 {
		t.Fatal(state)
	}
	// Zero cooldown is valid but cannot make an accepted preview reusable.
	zero := UnbiddenRecallState{}
	p = previewUnbidden(t, records, 0, 0, zero)
	if err := p.Commit(&zero); err != nil {
		t.Fatal(err)
	}
	if err := p.Commit(&zero); err == nil {
		t.Fatal("reused preview")
	}
	if len(zero.Entries) != 0 {
		t.Fatal(zero)
	}
	previewUnbidden(t, records, 0, 0, zero)
}

func TestRejectedPreviewDoesNotConsumeCooldown(t *testing.T) {
	state := UnbiddenRecallState{}
	records := unbiddenRecords()
	rejected := previewUnbidden(t, records, 10, 100, state)
	again := previewUnbidden(t, records, 10, 100, state)
	if !reflect.DeepEqual(rejected.Record(), again.Record()) {
		t.Fatal("rejection consumed cooldown")
	}
	if err := again.Commit(&state); err != nil {
		t.Fatal(err)
	}
	before := cloneUnbiddenState(state)
	if err := rejected.Commit(&state); err == nil || !reflect.DeepEqual(state, before) {
		t.Fatal("stale preview committed")
	}
	// The preview retains its own state snapshot and cannot be tricked by aliasing.
	p := previewUnbidden(t, records, 11, 100, state)
	state.Entries[0].UntilMS++
	before = cloneUnbiddenState(state)
	if err := p.Commit(&state); err == nil || !reflect.DeepEqual(state, before) {
		t.Fatal("changed state accepted")
	}
	var invalid UnbiddenRecallPreview
	if err := invalid.Commit(&state); err == nil {
		t.Fatal("zero preview accepted")
	}
	if err := p.Commit(nil); err == nil {
		t.Fatal("nil state accepted")
	}
	var absent *UnbiddenRecallPreview
	if err := absent.Commit(&state); err == nil {
		t.Fatal("nil preview accepted")
	}
}

func TestUnbiddenNoMatch(t *testing.T) {
	for _, text := range []string{"", "unrelated", "RED door"} {
		q := unbiddenQuery()
		q.Text = text
		if text == "RED door" {
			q.Limit = 0
		}
		state := UnbiddenRecallState{}
		p, err := UnbiddenRecall(unbiddenRecords(), q, 10, 100, state)
		if err != nil || p != nil || state.Revision != 0 {
			t.Fatalf("%q: %v %v", text, p, err)
		}
	}
	p, err := UnbiddenRecall(nil, unbiddenQuery(), 0, 100, UnbiddenRecallState{})
	if err != nil || p != nil {
		t.Fatal(p, err)
	}
}

func TestUnbiddenRefusalAtomic(t *testing.T) {
	type input struct {
		records       []RecallRecord
		q             RecallQuery
		now, cooldown uint64
		state         UnbiddenRecallState
	}
	valid := func() input {
		return input{unbiddenRecords(), unbiddenQuery(), 10, 100, UnbiddenRecallState{Revision: 1, LastCommittedMS: 5, Entries: []UnbiddenCooldown{{"a", 105}}}}
	}
	cases := map[string]func(*input){
		"backwards":            func(i *input) { i.now = 4 },
		"addition overflow":    func(i *input) { i.cooldown = math.MaxUint64 },
		"revision overflow":    func(i *input) { i.state.Revision = math.MaxUint64 },
		"duplicate record":     func(i *input) { i.records = append(i.records, i.records[0]) },
		"duplicate state":      func(i *input) { i.state.Entries = append(i.state.Entries, i.state.Entries[0]) },
		"bad state ID":         func(i *input) { i.state.Entries[0].ID = "" },
		"bad deadline":         func(i *input) { i.state.Entries[0].UntilMS = 5 },
		"uninitialized state":  func(i *input) { i.state.Revision = 0 },
		"too many records":     func(i *input) { i.records = make([]RecallRecord, MaxRecallRecords+1) },
		"too much state":       func(i *input) { i.state.Entries = make([]UnbiddenCooldown, MaxRecallRecords+1) },
		"output limit":         func(i *input) { i.q.Limit = 2 },
		"negative output":      func(i *input) { i.q.Limit = -1 },
		"query bytes":          func(i *input) { i.q.Text = strings.Repeat("x", MaxRecallQueryBytes+1) },
		"suppressed malformed": func(i *input) { i.records[1].WeightPermille = 0 },
		"unmatched future":     func(i *input) { i.records[2].LastUsedMS = 11 },
		"disabled duplicate":   func(i *input) { i.q.Limit = 0; i.records = append(i.records, i.records[0]) },
		"state full": func(i *input) {
			i.state.Entries = nil
			for n := 0; n < MaxRecallRecords; n++ {
				i.state.Entries = append(i.state.Entries, UnbiddenCooldown{ID: strings.Repeat("x", n/100+1) + string(rune(0x100+n)), UntilMS: 105})
			}
		},
	}
	for name, change := range cases {
		t.Run(name, func(t *testing.T) {
			i := valid()
			change(&i)
			before := cloneUnbiddenState(i.state)
			p, err := UnbiddenRecall(i.records, i.q, i.now, i.cooldown, i.state)
			if err == nil || p != nil || !reflect.DeepEqual(before, i.state) {
				t.Fatalf("non-atomic refusal: %v %v", p, err)
			}
		})
	}
	// Exact time addition and entry bounds are supported; expired entries reclaim capacity.
	i := valid()
	i.now = math.MaxUint64 - 100
	p := previewUnbidden(t, i.records, i.now, 100, i.state)
	state := i.state
	if err := p.Commit(&state); err != nil {
		t.Fatal(err)
	}
	if len(state.Entries) != 1 || state.Entries[0].UntilMS != math.MaxUint64 {
		t.Fatal(state)
	}
}

func TestUnbiddenDeterministicReplay(t *testing.T) {
	run := func(reverse bool) ([]RecallHit, UnbiddenRecallState) {
		records := unbiddenRecords()
		// Exercise the existing deterministic forgetting draw as well as pinned ties.
		records[2].Pinned = false
		records[2].StabilityMS = 100
		if reverse {
			records[0], records[2] = records[2], records[0]
		}
		state := UnbiddenRecallState{}
		var hits []RecallHit
		for _, now := range []uint64{0, 1, 2, 3, 100, 101, 102, 103} {
			p, err := UnbiddenRecall(records, unbiddenQuery(), now, 100, state)
			if err != nil {
				t.Fatal(err)
			}
			if p != nil {
				hits = append(hits, p.Record())
				if err := p.Commit(&state); err != nil {
					t.Fatal(err)
				}
			}
		}
		return hits, state
	}
	a, sa := run(false)
	b, sb := run(true)
	if len(a) == 0 || !reflect.DeepEqual(a, b) || !reflect.DeepEqual(sa, sb) {
		t.Fatalf("replay differs: %v %v", a, b)
	}
}

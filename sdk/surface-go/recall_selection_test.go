package surface

import (
	"encoding/json"
	"fmt"
	"math"
	"reflect"
	"strings"
	"testing"
)

func recallFixture(id string) RecallRecord {
	return RecallRecord{ID: id, Text: "Door door RED café_42", Tags: []string{"HOME home", "door"}, WeightPermille: 1000, StabilityMS: RecallDayMS}
}

func recallQuery() RecallQuery {
	return RecallQuery{Text: "RED door 42", Tags: []string{"home"}, Seed: 7, Limit: 8, ForgetfulnessPermille: 1000}
}

// Fixed vectors evaluated with the Rust u128 chance_ppm reference. In particular
// these distinguish integer sqrt from rounding, and catch overflowing 81*s*PPM².
func TestRecallRustChanceVectors(t *testing.T) {
	for _, v := range []struct{ elapsed, stability, want uint64 }{
		{0, 0, 1000000}, {1, 0, 900000}, {10, 1, 546711},
		{RecallDayMS, RecallDayMS, 900000},
		{10 * RecallDayMS, RecallDayMS, 546711},
		{math.MaxUint64, math.MaxUint64, 900000},
		{math.MaxUint64, 1, 0}, {1, math.MaxUint64, 999999},
	} {
		if got := RecallChancePPM(v.elapsed, v.stability); got != v.want {
			t.Errorf("chance(%d,%d)=%d, want %d", v.elapsed, v.stability, got, v.want)
		}
	}
}

func TestRecallTenMemoryDayCurveAndPinning(t *testing.T) {
	r := recallFixture("promise")
	q := recallQuery()
	var prior uint64 = RecallPPM
	for day := uint64(0); day <= 10; day++ {
		chance := RecallChancePPM(day*RecallDayMS, r.StabilityMS)
		if chance > prior {
			t.Fatal("chance increased without use")
		}
		prior = chance
	}
	if prior != 546711 {
		t.Fatal(prior)
	}
	r.Pinned = true
	h, err := SelectRecall([]RecallRecord{r}, q, math.MaxUint64)
	if err != nil || len(h) != 1 || h[0].ChancePPM != RecallPPM {
		t.Fatalf("pin: %v %v", h, err)
	}
	q.Text, q.Tags = "unrelated", nil
	h, err = SelectRecall([]RecallRecord{r}, q, 0)
	if err != nil || len(h) != 0 {
		t.Fatalf("pin bypassed relevance: %v %v", h, err)
	}
}

func TestRecallRustRankingSeedAndTieVectors(t *testing.T) {
	// Rust FNV-1a(seed.to_le_bytes() || id) modulo PPM vectors.
	for _, v := range []struct {
		seed uint64
		id   string
		want uint64
	}{
		{0, "a", 678636}, {7, "a", 563801}, {math.MaxUint64, "é", 327657},
	} {
		if got := recallDraw(v.seed, v.id); got != v.want {
			t.Errorf("draw(%d,%q)=%d want %d", v.seed, v.id, got, v.want)
		}
	}
	a, b, c := recallFixture("a"), recallFixture("b"), recallFixture("c")
	b.WeightPermille = 2000
	q := recallQuery()
	q.ForgetfulnessPermille = 0
	q.Limit = 2
	h, err := SelectRecall([]RecallRecord{c, a, b}, q, math.MaxUint64)
	want := []RecallHit{{ID: "b", Text: b.Text, Score: 10000, ChancePPM: RecallPPM}, {ID: "a", Text: a.Text, Score: 5000, ChancePPM: RecallPPM}}
	if err != nil || !reflect.DeepEqual(h, want) {
		t.Fatalf("ranking: %v %v", h, err)
	}
	q.ForgetfulnessPermille, q.Limit = 1000, 8
	for _, seed := range []uint64{0, 7} {
		q.Seed = seed
		h, err = SelectRecall([]RecallRecord{c, b, a}, q, 10*RecallDayMS)
		if err != nil {
			t.Fatal(err)
		}
		if seed == 0 && len(h) != 0 {
			t.Fatalf("Rust seed=0 vector: %v", h)
		}
		if seed == 7 && (len(h) != 1 || h[0].ID != "c" || h[0].Score != 5000 || h[0].ChancePPM != 546711) {
			t.Fatalf("Rust seed=7 vector: %v", h)
		}
		// Deterministic draw, not score scaling by chance. Reversing the input
		// must not change either selection or the score/ID tie order.
		rev, err := SelectRecall([]RecallRecord{a, b, c}, q, 10*RecallDayMS)
		if err != nil || !reflect.DeepEqual(h, rev) {
			t.Fatalf("order: %v %v", h, rev)
		}
	}
}

func TestRecallEmptyZeroLimitAndNoMatches(t *testing.T) {
	q := recallQuery()
	for _, records := range [][]RecallRecord{nil, {}, {recallFixture("a")}} {
		q.Limit = 0
		h, err := SelectRecall(records, q, 0)
		if err != nil || len(h) != 0 {
			t.Fatalf("zero: %v %v", h, err)
		}
	}
	q = recallQuery()
	q.Text = ""
	q.Tags = nil
	h, err := SelectRecall([]RecallRecord{recallFixture("a")}, q, 0)
	if err != nil || len(h) != 0 {
		t.Fatalf("empty query: %v %v", h, err)
	}
}

func TestRecallAtomicRefusal(t *testing.T) {
	type input struct {
		records []RecallRecord
		query   RecallQuery
		now     uint64
	}
	base := func() input {
		return input{[]RecallRecord{recallFixture("valid"), recallFixture("last")}, recallQuery(), 0}
	}
	cases := map[string]func(*input){
		"record count":         func(x *input) { x.records = make([]RecallRecord, MaxRecallRecords+1) },
		"empty ID":             func(x *input) { x.records[1].ID = "" },
		"long ID":              func(x *input) { x.records[1].ID = strings.Repeat("i", MaxRecallIDBytes+1) },
		"control ID":           func(x *input) { x.records[1].ID = "bad\u0085" },
		"invalid UTF8 ID":      func(x *input) { x.records[1].ID = "\xff" },
		"duplicate":            func(x *input) { x.records[1].ID = x.records[0].ID },
		"empty text":           func(x *input) { x.records[1].Text = "" },
		"text size":            func(x *input) { x.records[1].Text = strings.Repeat("a", MaxRecallTextBytes+1) },
		"text UTF8":            func(x *input) { x.records[1].Text = "\xff" },
		"zero weight":          func(x *input) { x.records[1].WeightPermille = 0 },
		"max weight":           func(x *input) { x.records[1].WeightPermille = MaxRecallWeightPermille + 1 },
		"uint32 weight":        func(x *input) { x.records[1].WeightPermille = math.MaxUint32 },
		"time":                 func(x *input) { x.records[1].LastUsedMS = 1 },
		"pinned time":          func(x *input) { x.records[1].Pinned = true; x.records[1].LastUsedMS = math.MaxUint64 },
		"record tags":          func(x *input) { x.records[1].Tags = make([]string, MaxRecallTags+1) },
		"record tag bytes":     func(x *input) { x.records[1].Tags = []string{strings.Repeat("x", MaxRecallTagBytes+1)} },
		"record tag terms":     func(x *input) { x.records[1].Tags = []string{"a b c d e f g h i"} },
		"record tag UTF8":      func(x *input) { x.records[1].Tags = []string{"\xff"} },
		"query bytes":          func(x *input) { x.query.Text = strings.Repeat("q", MaxRecallQueryBytes+1) },
		"query UTF8":           func(x *input) { x.query.Text = "\xff" },
		"query tags":           func(x *input) { x.query.Tags = make([]string, MaxRecallTags+1) },
		"query tag bytes":      func(x *input) { x.query.Tags = []string{strings.Repeat("x", MaxRecallTagBytes+1)} },
		"query tag terms":      func(x *input) { x.query.Tags = []string{"a b c d e f g h i"} },
		"query tag UTF8":       func(x *input) { x.query.Tags = []string{"\xff"} },
		"negative limit":       func(x *input) { x.query.Limit = -1 },
		"output limit":         func(x *input) { x.query.Limit = MaxRecallHits + 1 },
		"max int limit":        func(x *input) { x.query.Limit = math.MaxInt },
		"forgetfulness":        func(x *input) { x.query.ForgetfulnessPermille = MaxRecallForgetfulnessPermille + 1 },
		"uint32 forgetfulness": func(x *input) { x.query.ForgetfulnessPermille = math.MaxUint32 },
	}
	for name, change := range cases {
		t.Run(name, func(t *testing.T) {
			x := base()
			change(&x)
			before, _ := json.Marshal(x.records)
			qb, _ := json.Marshal(x.query)
			h, err := SelectRecall(x.records, x.query, x.now)
			if err == nil || h != nil {
				t.Fatalf("not atomic refusal: %v %v", h, err)
			}
			after, _ := json.Marshal(x.records)
			qa, _ := json.Marshal(x.query)
			if string(before) != string(after) || string(qb) != string(qa) {
				t.Fatal("mutated on refusal")
			}
			if name != "negative limit" && name != "output limit" && name != "max int limit" {
				x.query.Limit = 0
				if h, err = SelectRecall(x.records, x.query, x.now); err == nil || h != nil {
					t.Fatal("zero limit bypassed validation")
				}
			}
		})
	}
}

func TestRecallMaximumBoundsAndOverflow(t *testing.T) {
	tags := []string{"a", "b", "c", "d", "e", "f", "g", strings.Repeat("h", MaxRecallTagBytes)}
	records := make([]RecallRecord, MaxRecallRecords)
	for i := range records {
		records[i] = RecallRecord{
			ID: fmt.Sprintf("%0128d", i), Text: strings.Repeat("x ", MaxRecallTextBytes/2), Tags: tags,
			WeightPermille: MaxRecallWeightPermille, LastUsedMS: math.MaxUint64, StabilityMS: math.MaxUint64,
		}
	}
	q := RecallQuery{Text: strings.Repeat("x ", MaxRecallQueryBytes/2), Tags: tags, Limit: MaxRecallHits, Seed: math.MaxUint64, ForgetfulnessPermille: MaxRecallForgetfulnessPermille}
	h, err := SelectRecall(records, q, math.MaxUint64)
	if err != nil || len(h) != MaxRecallHits {
		t.Fatalf("max: %v %v", h, err)
	}
	for i, hit := range h {
		if hit.ID != records[i].ID || hit.Score != 1700000 || hit.ChancePPM != RecallPPM {
			t.Fatal(hit)
		}
	}
	for _, v := range []struct {
		delta    uint64
		permille uint32
		want     uint64
	}{
		{math.MaxUint64, 1000, math.MaxUint64}, {math.MaxUint64, 1000000, math.MaxUint64},
		{math.MaxUint64, 0, 0}, {999, 1, 0}, {1000, 1, 1},
	} {
		if got := recallElapsed(v.delta, v.permille); got != v.want {
			t.Fatalf("elapsed: %d want %d", got, v.want)
		}
	}
	r := recallFixture("edge")
	r.StabilityMS = math.MaxUint64
	q = recallQuery()
	q.ForgetfulnessPermille = MaxRecallForgetfulnessPermille
	h, err = SelectRecall([]RecallRecord{r}, q, math.MaxUint64)
	if err != nil {
		t.Fatal(err)
	}
	for _, hit := range h {
		if hit.ChancePPM != 900000 {
			t.Fatal(hit)
		}
	}
}

func TestRecallOfflineReplayImmutableInput(t *testing.T) {
	records := []RecallRecord{recallFixture("a"), recallFixture("b"), recallFixture("c")}
	q := recallQuery()
	type event struct {
		Records []RecallRecord
		Query   RecallQuery
		Now     uint64
	}
	e := event{records, q, 10 * RecallDayMS}
	journal, err := json.Marshal(e)
	if err != nil {
		t.Fatal(err)
	}
	first, err := SelectRecall(records, q, e.Now)
	if err != nil {
		t.Fatal(err)
	}
	for i := 0; i < 5; i++ {
		var replay event
		if err = json.Unmarshal(journal, &replay); err != nil {
			t.Fatal(err)
		}
		got, err := SelectRecall(replay.Records, replay.Query, replay.Now)
		if err != nil || !reflect.DeepEqual(first, got) {
			t.Fatalf("offline replay: %v %v", got, err)
		}
	}
	after, _ := json.Marshal(e)
	if string(after) != string(journal) {
		t.Fatal("selection mutated inputs")
	}
	if len(first) == 0 {
		t.Fatal("fixture must select hits")
	}
	first[0].Text = "changed output"
	again, err := SelectRecall(records, q, e.Now)
	if err != nil || again[0].Text == first[0].Text {
		t.Fatal("output aliases input")
	}
}

func ExampleSelectRecall() {
	// The caller has already authorized these records. Selection is not an
	// authorization check, and nothing is injected into a provider implicitly.
	records := []RecallRecord{{ID: "owner-promise", Text: "Keep the door closed.", WeightPermille: 1000, Pinned: true, StabilityMS: RecallDayMS}}
	hits, err := SelectRecall(records, RecallQuery{Text: "door", Seed: 42, Limit: 2, ForgetfulnessPermille: 1000}, 10*RecallDayMS)
	if err != nil {
		panic(err)
	}
	context := make([]PlanningJSON, 0, len(hits))
	for _, hit := range hits {
		context = append(context, PlanningObject(map[string]PlanningJSON{"id": PlanningString(hit.ID), "text": PlanningString(hit.Text)}))
	}
	prompt := PlanningPrompt{Identity: "helper", Observations: PlanningObject(map[string]PlanningJSON{"selected_memories": PlanningArray(context...)})}
	_, user := prompt.Build()
	fmt.Println(user)
	// Output: {"observations":{"selected_memories":[{"id":"owner-promise","text":"Keep the door closed."}]},"events":null,"goals":null,"program":null}
}

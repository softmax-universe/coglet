package surface

import (
	"crypto/sha256"
	"encoding/json"
	"fmt"
	"math"
	"reflect"
	"strings"
	"testing"
)

func embeddingFixture() ([]RecallRecord, EmbeddingRecallQuery, []RecordedRecallVector) {
	records := []RecallRecord{
		{ID: "cat", Text: "the cat sat on the warm mat", WeightPermille: 1000, StabilityMS: 4 * RecallDayMS},
		{ID: "car", Text: "the red car needs fuel", WeightPermille: 1000, StabilityMS: 4 * RecallDayMS},
		{ID: "dog", Text: "walk the dog at noon", WeightPermille: 1000, StabilityMS: 4 * RecallDayMS},
	}
	q := EmbeddingRecallQuery{RecallQuery: RecallQuery{Text: "kitten", Seed: 7, Limit: 8, ForgetfulnessPermille: 1000}, QueryKey: "q1", BaselinePPM: 300000}
	vectors := []RecordedRecallVector{{"cat", []int16{1000, 100, 0}}, {"car", []int16{0, 1000, 200}}, {"dog", []int16{900, 300, 0}}, {"q1", []int16{1000, 150, 0}}}
	return records, q, vectors
}

func TestEmbeddingRecallRustCosineVectors(t *testing.T) {
	// Integer reference: sdk/memory/src/recall.rs cosine_ppm, not a float
	// approximation nor sqrt(normA)*sqrt(normB). Signed division truncates to zero.
	for _, v := range []struct {
		a, b []int16
		want int64
	}{
		{[]int16{1000, 150, 0}, []int16{1000, 100, 0}, 998788},
		{[]int16{1000, 150, 0}, []int16{0, 1000, 200}, 145459},
		{[]int16{1000, 150, 0}, []int16{900, 300, 0}, 985096},
		{[]int16{1, 1}, []int16{1, 2}, 948683},
		{[]int16{1, 1}, []int16{-1, -2}, -948683},
		{[]int16{1, 0}, []int16{0, 1}, 0},
		{[]int16{0, 0}, []int16{1, 2}, 0},
		{nil, nil, 0}, {[]int16{1}, []int16{1, 2}, 0},
		{[]int16{-32768, 32767}, []int16{-32768, 32767}, 1000000},
		{[]int16{-32768, 32767}, []int16{32767, -32768}, -999999},
	} {
		if got := recallCosinePPM(v.a, v.b); got != v.want {
			t.Errorf("cosine(%v,%v)=%d want %d", v.a, v.b, got, v.want)
		}
	}
	extreme := make([]int16, 64)
	for i := range extreme {
		extreme[i] = -32768
	}
	if got := recallCosinePPM(extreme, extreme); got != 1000000 {
		t.Fatal(got)
	}
}

func TestEmbeddingRecallRanksWithoutWordOverlap(t *testing.T) {
	r, q, v := embeddingFixture()
	lexical, err := SelectRecall(r, q.RecallQuery, RecallDayMS)
	if err != nil || len(lexical) != 0 {
		t.Fatalf("lexical control: %v %v", lexical, err)
	}
	got, err := SelectEmbeddingRecall(r, q, v, RecallDayMS)
	want := []RecallHit{{"cat", r[0].Text, 2994, 971908}, {"dog", r[2].Text, 2936, 971908}}
	if err != nil || !reflect.DeepEqual(got, want) {
		t.Fatalf("embedding-only: %+v %v want %+v", got, err, want)
	}
	// Pinning is not a relevance exemption; an unrelated car is still absent.
	r[1].Pinned = true
	again, err := SelectEmbeddingRecall(r, q, v, RecallDayMS)
	if err != nil || !reflect.DeepEqual(got, again) {
		t.Fatal(again, err)
	}
}

func TestEmbeddingRecallBaselineAndMissingVectors(t *testing.T) {
	r := []RecallRecord{{ID: "m", Text: "fruit", WeightPermille: 1000, Pinned: true}}
	q := EmbeddingRecallQuery{RecallQuery: RecallQuery{Limit: 8}, QueryKey: "q", BaselinePPM: 950000}
	v := []RecordedRecallVector{{"m", []int16{1, 1}}, {"q", []int16{1, 2}}}
	got, err := SelectEmbeddingRecall(r, q, v, 0)
	if err != nil || len(got) != 0 {
		t.Fatal("3/sqrt(10) below .95", got, err)
	}
	q.BaselinePPM = 300000
	got, err = SelectEmbeddingRecall(r, q, v, 0)
	if err != nil || len(got) != 1 || got[0].Score != 2780 {
		t.Fatal(got, err)
	}
	// Test baseline equality, above/below it, and integer score truncation.
	v[0].Vector = []int16{3, 4}
	v[1].Vector = []int16{1, 0}
	for _, tc := range []struct {
		base  uint32
		score uint64
	}{{0, 1800}, {300000, 1285}, {599999, 0}, {600000, 0}, {600001, 0}, {999999, 0}} {
		q.BaselinePPM = tc.base
		got, err = SelectEmbeddingRecall(r, q, v, 0)
		if err != nil {
			t.Fatal(err)
		}
		if tc.score == 0 {
			if len(got) != 0 {
				t.Fatal(tc, got)
			}
		} else if len(got) != 1 || got[0].Score != tc.score {
			t.Fatal(tc, got)
		}
	}
	// Bad/missing record vectors contribute zero, preserving lexical/tag scores.
	q.Text = "fruit"
	q.Tags = []string{"ripe"}
	q.BaselinePPM = 0
	r[0].Tags = []string{"ripe"}
	for _, vecs := range [][]RecordedRecallVector{
		{{"q", []int16{1, 0}}},
		{{"m", []int16{1}}, {"q", []int16{1, 0}}},
		{{"m", []int16{0, 0}}, {"q", []int16{1, 0}}},
		{{"m", []int16{1, 0}}, {"q", []int16{0, 0}}},
		{{"m", []int16{-1, 0}}, {"q", []int16{1, 0}}},
	} {
		got, err = SelectEmbeddingRecall(r, q, vecs, 0)
		if err != nil || len(got) != 1 || got[0].Score != 3000 {
			t.Fatal(got, err)
		}
	}
}

func TestEmbeddingRecallSeedWeightAndTieParity(t *testing.T) {
	a, b, c := recallFixture("a"), recallFixture("b"), recallFixture("c")
	b.WeightPermille = 2000
	r := []RecallRecord{c, a, b}
	q := EmbeddingRecallQuery{RecallQuery: recallQuery(), QueryKey: "q"}
	v := []RecordedRecallVector{{"q", []int16{1}}, {"a", []int16{1}}, {"b", []int16{1}}, {"c", []int16{1}}}
	q.ForgetfulnessPermille = 0
	q.Limit = 2
	got, err := SelectEmbeddingRecall(r, q, v, math.MaxUint64)
	want := []RecallHit{{"b", b.Text, 16000, RecallPPM}, {"a", a.Text, 8000, RecallPPM}}
	if err != nil || !reflect.DeepEqual(got, want) {
		t.Fatal(got, err)
	}
	q.ForgetfulnessPermille = 1000
	q.Limit = 8
	for _, seed := range []uint64{0, 7} {
		q.Seed = seed
		got, err = SelectEmbeddingRecall(r, q, v, 10*RecallDayMS)
		if err != nil {
			t.Fatal(err)
		}
		if seed == 0 && len(got) != 0 {
			t.Fatal(got)
		}
		if seed == 7 && !reflect.DeepEqual(got, []RecallHit{{"c", c.Text, 8000, 546711}}) {
			t.Fatal(got)
		}
	}
	// Raw UTF-8 ties, no normalization or locale comparison, max eight hits.
	r = nil
	v = v[:1]
	q.ForgetfulnessPermille = 0
	q.Text = ""
	q.Tags = nil
	for _, id := range []string{"é", "e\u0301", "z", "a", "A", "0", "9", "b", "c", "d"} {
		r = append(r, RecallRecord{ID: id, Text: "unrelated", WeightPermille: 1000})
		v = append(v, RecordedRecallVector{id, []int16{1}})
	}
	got, err = SelectEmbeddingRecall(r, q, v, 0)
	ids := []string{}
	for _, h := range got {
		ids = append(ids, h.ID)
	}
	if err != nil || !reflect.DeepEqual(ids, []string{"0", "9", "A", "a", "b", "c", "d", "e\u0301"}) {
		t.Fatal(ids, err)
	}
	// Weight is applied after summing all relevance components, with truncation.
	r = []RecallRecord{{ID: "a", Text: "fruit", WeightPermille: 1}}
	v = []RecordedRecallVector{{"a", []int16{3, 4}}, {"q", []int16{1, 0}}}
	q.Text = "fruit"
	q.BaselinePPM = 300000
	got, err = SelectEmbeddingRecall(r, q, v, math.MaxUint64)
	if err != nil || len(got) != 1 || got[0].Score != 2 {
		t.Fatal(got, err)
	}
}

type embeddingInput struct {
	Records []RecallRecord
	Query   EmbeddingRecallQuery
	Vectors []RecordedRecallVector
	Now     uint64
}

func embeddingInputFixture() embeddingInput {
	r, q, v := embeddingFixture()
	return embeddingInput{r, q, v, 0}
}
func embeddingBytes(t *testing.T, x any) []byte {
	t.Helper()
	b, err := json.Marshal(x)
	if err != nil {
		t.Fatal(err)
	}
	return b
}

func TestEmbeddingRecallWholeInputValidation(t *testing.T) {
	cases := map[string]func(*embeddingInput){
		"table count":         func(x *embeddingInput) { x.Vectors = make([]RecordedRecallVector, MaxRecallVectors+1) },
		"empty vector key":    func(x *embeddingInput) { x.Vectors = append(x.Vectors, RecordedRecallVector{"", []int16{1}}) },
		"long vector key":     func(x *embeddingInput) { x.Vectors[0].Key = strings.Repeat("x", 129) },
		"control key":         func(x *embeddingInput) { x.Vectors[0].Key = "bad\u0085" },
		"UTF8 key":            func(x *embeddingInput) { x.Vectors[0].Key = "\xff" },
		"duplicate vector":    func(x *embeddingInput) { x.Vectors = append(x.Vectors, x.Vectors[0]) },
		"unused empty vector": func(x *embeddingInput) { x.Vectors = append(x.Vectors, RecordedRecallVector{"unused", nil}) },
		"unused long vector": func(x *embeddingInput) {
			x.Vectors = append(x.Vectors, RecordedRecallVector{"unused", make([]int16, 65)})
		},
		"query key":         func(x *embeddingInput) { x.Query.QueryKey = "" },
		"query key UTF8":    func(x *embeddingInput) { x.Query.QueryKey = "\xff" },
		"query key control": func(x *embeddingInput) { x.Query.QueryKey = "q\n" },
		"query key long":    func(x *embeddingInput) { x.Query.QueryKey = strings.Repeat("q", 129) },
		"missing query":     func(x *embeddingInput) { x.Query.QueryKey = "absent" },
		"baseline":          func(x *embeddingInput) { x.Query.BaselinePPM = 1000000 },
		"baseline uint32":   func(x *embeddingInput) { x.Query.BaselinePPM = math.MaxUint32 },
		"duplicate record":  func(x *embeddingInput) { x.Records[2].ID = x.Records[0].ID },
		"record ID":         func(x *embeddingInput) { x.Records[2].ID = "" },
		"record ID UTF8":    func(x *embeddingInput) { x.Records[2].ID = "\xff" },
		"record count":      func(x *embeddingInput) { x.Records = make([]RecallRecord, MaxRecallRecords+1) },
		"record text":       func(x *embeddingInput) { x.Records[2].Text = "" },
		"record text size":  func(x *embeddingInput) { x.Records[2].Text = strings.Repeat("x", MaxRecallTextBytes+1) },
		"record text UTF8":  func(x *embeddingInput) { x.Records[2].Text = "\xff" },
		"weight zero":       func(x *embeddingInput) { x.Records[2].WeightPermille = 0 },
		"weight high":       func(x *embeddingInput) { x.Records[2].WeightPermille = 100001 },
		"future pin":        func(x *embeddingInput) { x.Records[2].Pinned = true; x.Records[2].LastUsedMS = 1 },
		"record tag count":  func(x *embeddingInput) { x.Records[2].Tags = make([]string, 9) },
		"record tag terms":  func(x *embeddingInput) { x.Records[2].Tags = []string{"a b c d e f g h i"} },
		"record tag bytes":  func(x *embeddingInput) { x.Records[2].Tags = []string{strings.Repeat("x", 129)} },
		"record tag UTF8":   func(x *embeddingInput) { x.Records[2].Tags = []string{"\xff"} },
		"query text":        func(x *embeddingInput) { x.Query.Text = strings.Repeat("x", 4097) },
		"query UTF8":        func(x *embeddingInput) { x.Query.Text = "\xff" },
		"query tags":        func(x *embeddingInput) { x.Query.Tags = make([]string, 9) },
		"query tag terms":   func(x *embeddingInput) { x.Query.Tags = []string{"a b c d e f g h i"} },
		"query tag bytes":   func(x *embeddingInput) { x.Query.Tags = []string{strings.Repeat("x", 129)} },
		"query tag UTF8":    func(x *embeddingInput) { x.Query.Tags = []string{"\xff"} },
		"forgetfulness":     func(x *embeddingInput) { x.Query.ForgetfulnessPermille = 1000001 },
	}
	for name, change := range cases {
		t.Run(name, func(t *testing.T) {
			for _, limit := range []int{0, 8} {
				x := embeddingInputFixture()
				change(&x)
				x.Query.Limit = limit
				before := embeddingBytes(t, x)
				got, err := SelectEmbeddingRecall(x.Records, x.Query, x.Vectors, x.Now)
				if err == nil || got != nil {
					t.Fatalf("partial/no refusal: %v %v", got, err)
				}
				if !reflect.DeepEqual(before, embeddingBytes(t, x)) {
					t.Fatal("mutated refused input")
				}
			}
		})
	}
	for _, limit := range []int{-1, 9, math.MaxInt} {
		x := embeddingInputFixture()
		x.Query.Limit = limit
		if got, err := SelectEmbeddingRecall(x.Records, x.Query, x.Vectors, 0); err == nil || got != nil {
			t.Fatal(got, err)
		}
	}
	// Inclusive bounds, all unused vector entries checked, empty records allowed.
	x := embeddingInputFixture()
	x.Records = nil
	x.Query.Limit = 0
	x.Vectors = make([]RecordedRecallVector, MaxRecallVectors)
	for i := range x.Vectors {
		x.Vectors[i] = RecordedRecallVector{fmt.Sprintf("%0128d", i), make([]int16, 64)}
	}
	x.Query.QueryKey = x.Vectors[len(x.Vectors)-1].Key
	x.Query.BaselinePPM = 999999
	if got, err := SelectEmbeddingRecall(nil, x.Query, x.Vectors, 0); err != nil || len(got) != 0 {
		t.Fatal(got, err)
	}
}

func TestEmbeddingRecallOfflineRecordedReplay(t *testing.T) {
	x := embeddingInputFixture()
	x.Now = RecallDayMS
	before := embeddingBytes(t, x)
	want, err := SelectEmbeddingRecall(x.Records, x.Query, x.Vectors, x.Now)
	if err != nil {
		t.Fatal(err)
	}
	digest := sha256.Sum256(embeddingBytes(t, want))
	for run := 0; run < 6; run++ {
		var replay embeddingInput
		if err := json.Unmarshal(before, &replay); err != nil {
			t.Fatal(err)
		}
		// Reorder both caller-owned slices; results must be byte-identical.
		for i := 0; i < run%3; i++ {
			replay.Records = append(replay.Records[1:], replay.Records[0])
		}
		for i := 0; i < run%4; i++ {
			replay.Vectors = append(replay.Vectors[1:], replay.Vectors[0])
		}
		got, err := SelectEmbeddingRecall(replay.Records, replay.Query, replay.Vectors, replay.Now)
		if err != nil || sha256.Sum256(embeddingBytes(t, got)) != digest {
			t.Fatal(got, err)
		}
	}
	if !reflect.DeepEqual(before, embeddingBytes(t, x)) {
		t.Fatal("mutated successful input")
	}
	want[0].ID = "edited"
	want[0].Text = "edited"
	again, err := SelectEmbeddingRecall(x.Records, x.Query, x.Vectors, x.Now)
	if err != nil || sha256.Sum256(embeddingBytes(t, again)) != digest {
		t.Fatal("output aliases input", again, err)
	}
}

func ExampleSelectEmbeddingRecall() {
	// The application already authorized these records and recorded vectors.
	records := []RecallRecord{{ID: "cat", Text: "the cat sat on the warm mat", WeightPermille: 1000, Pinned: true}}
	vectors := []RecordedRecallVector{{Key: "cat", Vector: []int16{1000, 100, 0}}, {Key: "query", Vector: []int16{1000, 150, 0}}}
	query := EmbeddingRecallQuery{RecallQuery: RecallQuery{Text: "kitten", Seed: 7, Limit: 2}, QueryKey: "query", BaselinePPM: 300000}
	hits, err := SelectEmbeddingRecall(records, query, vectors, 0)
	if err != nil {
		fmt.Println("recall refused:", err)
		return
	}
	for _, hit := range hits {
		fmt.Println(hit.ID, hit.Score)
	}
	// The application chooses whether to put these literal texts into context.

	// Output: cat 2994
}

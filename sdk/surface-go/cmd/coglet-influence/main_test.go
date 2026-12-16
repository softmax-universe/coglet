package main

import (
	"bytes"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

var binary string

func TestMain(m *testing.M) {
	dir, err := os.MkdirTemp("", "influence-command-")
	if err != nil {
		panic(err)
	}
	binary = filepath.Join(dir, "coglet-influence")
	cmd := exec.Command("go", "build", "-o", binary, ".")
	if b, err := cmd.CombinedOutput(); err != nil {
		panic(fmt.Sprintf("build: %v: %s", err, b))
	}
	code := m.Run()
	os.RemoveAll(dir)
	os.Exit(code)
}
func invoke(t *testing.T, input string, valid bool) ([]byte, report) {
	t.Helper()
	cmd := exec.Command(binary)
	cmd.Stdin = strings.NewReader(input)
	var out, diag bytes.Buffer
	cmd.Stdout, cmd.Stderr = &out, &diag
	err := cmd.Run()
	if valid {
		if err != nil || diag.Len() != 0 {
			t.Fatalf("command: %v: %s", err, diag.String())
		}
		var r report
		if err := json.Unmarshal(out.Bytes(), &r); err != nil {
			t.Fatal(err)
		}
		return out.Bytes(), r
	}
	if err == nil || out.Len() != 0 || diag.Len() == 0 {
		t.Fatalf("malformed accepted/partial: %v stdout=%q stderr=%q", err, out.String(), diag.String())
	}
	return diag.Bytes(), report{}
}
func encode(v any) string {
	b, err := json.Marshal(v)
	if err != nil {
		panic(err)
	}
	return string(b)
}
func ptr[T any](v T) *T { return &v }
func serve(e uint64, cs ...candidate) record {
	return record{Op: "serve", Episode: ptr(e), Candidates: cs}
}
func outcome(e uint64, id string, rev uint64, score int32) record {
	return record{Op: "outcome", Episode: ptr(e), ID: ptr(id), Revision: ptr(rev), Score: ptr(score)}
}
func rank(cs ...candidate) record { return record{Op: "rank", Candidates: cs} }

func TestSubprocessFiftyEpisodesRankingAndDeterminism(t *testing.T) {
	text := "unchanged 🐻 text\nwith braces { [ and \\\"quotes"
	cs := []candidate{{"a-unhelpful", 1, ptr(text)}, {"z-helpful", 1, ptr(text)}}
	records := []record{rank(cs...)}
	for e := uint64(1); e <= 50; e++ {
		records = append(records, serve(e, cs...), outcome(e, "a-unhelpful", 1, -1000), outcome(e, "z-helpful", 1, 1000))
	}
	records = append(records, rank(cs...))
	input := encode(records)
	original := input
	first, r := invoke(t, input, true)
	second, _ := invoke(t, input, true)
	if !bytes.Equal(first, second) {
		t.Fatal("replay not deterministic")
	}
	if input != original {
		t.Fatal("input changed")
	}
	before, after := r.Results[0].Ranking, r.Results[len(r.Results)-1].Ranking
	if before[0].ID != "a-unhelpful" || after[0].ID != "z-helpful" || after[0].WeightPPM <= 0 || after[1].WeightPPM >= 0 {
		t.Fatalf("ranking: before=%+v after=%+v", before, after)
	}
	for i, res := range r.Results {
		if res.Status == "refused" {
			t.Fatalf("unexpected refusal %d: %s", i, res.Refusal)
		}
		for _, c := range res.Ranking {
			if c.Text == nil || *c.Text != text {
				t.Fatal("text changed")
			}
		}
	}
	// Differential check is against the API, not a copy of the weight formula.
	ledger := surface.NewInfluenceLedger()
	for e := uint64(1); e <= 50; e++ {
		if _, err := ledger.Serve(e, []surface.InfluenceCandidate{{ID: cs[0].ID, Revision: 1}, {ID: cs[1].ID, Revision: 1}}); err != nil {
			t.Fatal(err)
		}
		ledger.RecordOutcome(e, cs[0].ID, 1, -1000)
		ledger.RecordOutcome(e, cs[1].ID, 1, 1000)
	}
	digest, err := ledger.Digest()
	if err != nil || r.Digest != digest || r.LastEpisode != 50 {
		t.Fatalf("ledger identity: %+v %v", r, err)
	}
	if after[0].WeightPPM != ledger.WeightPPM("z-helpful", 1) {
		t.Fatal("not Go ledger weight")
	}
}

func TestSubprocessIdentityRevisionsAndRefusals(t *testing.T) {
	a, b := candidate{ID: "a", Revision: 1}, candidate{ID: "b", Revision: 1}
	records := []record{
		serve(1, a, b), outcome(1, "a", 1, 1000), outcome(1, "a", 1, 1000), outcome(1, "a", 1, -1000),
		outcome(1, "a", 2, 1000), outcome(1, "other", 1, 1000), outcome(99, "a", 1, 1000),
		serve(2, candidate{ID: "a", Revision: 2}, candidate{ID: "b", Revision: 2}),
		outcome(1, "a", 1, 1000), outcome(1, "b", 1, 1000), serve(3, a),
		rank(candidate{ID: "a", Revision: 2}, candidate{ID: "b", Revision: 2}),
		outcome(2, "a", 2, 1001), outcome(2, "a", 2, 500), serve(2, a),
		rank(candidate{ID: "a", Revision: 18446744073709551615}),
	}
	_, r := invoke(t, encode(records), true)
	want := map[int]string{3: surface.ErrInfluenceConflict.Error(), 4: surface.ErrInfluenceRevisionMismatch.Error(), 5: surface.ErrInfluenceNotServed.Error(), 6: surface.ErrInfluenceUnknownEpisode.Error(), 9: surface.ErrInfluenceStale.Error(), 10: surface.ErrInfluenceStale.Error(), 12: surface.ErrInfluenceScoreRange.Error(), 14: surface.ErrInfluenceEpisodeOrder.Error()}
	for i, diag := range want {
		if r.Results[i].Status != "refused" || r.Results[i].Refusal != diag {
			t.Fatalf("%d: %+v", i, r.Results[i])
		}
	}
	for _, i := range []int{2, 8} {
		if r.Results[i].Status != "duplicate" {
			t.Fatalf("%d not duplicate", i)
		}
	}
	for _, c := range r.Results[11].Ranking {
		if c.WeightPPM != 0 || c.Revision != 2 {
			t.Fatal("revision didn't reset")
		}
	}
	if r.Results[15].Ranking[0].Revision != ^uint64(0) {
		t.Fatal("uint64 identity lost")
	}
}

func TestSubprocessEvictionAndAtomicRefusal(t *testing.T) {
	records := []record{}
	for e := uint64(1); e <= 257; e++ {
		records = append(records, serve(e, candidate{ID: "a", Revision: 1}))
	}
	records = append(records, outcome(1, "a", 1, 1000), serve(258, candidate{ID: "a", Revision: 0}), outcome(257, "a", 1, 1000))
	first, r := invoke(t, encode(records), true)
	second, _ := invoke(t, encode(records), true)
	if !bytes.Equal(first, second) {
		t.Fatal("refusals nondeterministic")
	}
	if r.Results[257].Refusal != surface.ErrInfluenceEvicted.Error() || r.Results[258].Status != "refused" || r.Results[259].Status != "applied" || r.LastEpisode != 257 || r.EvictedThrough != 1 {
		t.Fatalf("bad eviction/atomicity: %+v", r)
	}
}

func TestSubprocessMalformedAndBoundsNoPartialOutput(t *testing.T) {
	prefix := `{"op":"rank","candidates":[]}`
	cases := map[string]string{
		"duplicate":         `[{"op":"rank","op":"rank","candidates":[]}]`,
		"escaped-duplicate": `[{"op":"rank","\u006fp":"rank","candidates":[]}]`,
		"case-alias":        `[{"op":"rank","Op":"rank","candidates":[]}]`,
		"unknown":           `[{"op":"rank","candidates":[],"unknown":1}]`,
		"candidate-unknown": `[{"op":"rank","candidates":[{"id":"a","revision":1,"other":1}]}]`,
		"nested-duplicate":  `[{"op":"rank","candidates":[{"id":"a","id":"b","revision":1}]}]`,
		"overflow":          `[{"op":"serve","episode":18446744073709551616,"candidates":[]}]`,
		"revision-overflow": `[{"op":"rank","candidates":[{"id":"a","revision":18446744073709551616}]}]`,
		"score-overflow":    `[{"op":"outcome","episode":1,"id":"a","revision":1,"score_permille":2147483648}]`,
		"negative":          `[{"op":"serve","episode":-1,"candidates":[]}]`,
		"fraction":          `[{"op":"serve","episode":1.0,"candidates":[]}]`,
		"null":              `[{"op":"rank","candidates":null}]`,
		"missing":           `[{"op":"outcome","episode":1,"id":"a","revision":1}]`,
		"extra-op-field":    `[{"op":"rank","candidates":[],"episode":1}]`,
		"trailing":          "[" + prefix + "] []",
		"late-malformed":    "[" + prefix + `,{"op":"unknown"}]`,
		"bytes":             strings.Repeat(" ", maxBytes+1),
		"records":           "[" + strings.Repeat(prefix+",", maxRecords) + prefix + "]",
		"depth":             strings.Repeat("[", maxDepth+1) + strings.Repeat("]", maxDepth+1),
		"candidates":        `[{"op":"rank","candidates":[` + strings.Repeat(`{"id":"a","revision":1},`, 8) + `{"id":"b","revision":1}]}]`,
		"invalid-utf8":      "[\"" + string([]byte{255}) + "\"]",
		"root-object":       "{}", "empty": "", "truncated": "[" + prefix,
	}
	for name, input := range cases {
		t.Run(name, func(t *testing.T) { invoke(t, input, false) })
	}
}

func TestSubprocessUnicodeIdentityIsLossless(t *testing.T) {
	for _, input := range []string{
		`[{"op":"rank","candidates":[{"id":"\ud800","revision":1}]}]`,
		`[{"op":"serve","episode":1,"candidates":[{"id":"a","revision":1}]},{"op":"rank","candidates":[{"id":"a","revision":1,"text":"\ud801"}]}]`,
		`[{"op":"rank","candidates":[{"id":"a","revision":1,"text":"\udc00"}]}]`,
		`[{"op":"rank","candidates":[{"id":"a","revision":1,"text":"\ud800\u0041"}]}]`,
	} {
		invoke(t, input, false)
	}
	_, r := invoke(t, `[{"op":"rank","candidates":[{"id":"\ud83d\udc3b","revision":1,"text":"pair \ud83d\udc3b; literal \\ud800"}]}]`, true)
	c := r.Results[0].Ranking[0]
	if c.ID != "🐻" || c.Text == nil || *c.Text != "pair 🐻; literal \\ud800" {
		t.Fatalf("valid Unicode changed: %+v", c)
	}
}
func TestEmptyAndMaximumRecordBoundary(t *testing.T) {
	_, r := invoke(t, "[]", true)
	if len(r.Results) != 0 || r.LastEpisode != 0 {
		t.Fatal("empty replay")
	}
	// Primitive entries also have to respect the record bound before typed allocation.
	invoke(t, "["+strings.Repeat("0,", maxRecords)+"0]", false)
	input := "[" + strings.Repeat(`{"op":"rank","candidates":[]},`, maxRecords-1) + `{"op":"rank","candidates":[]}]`
	_, r = invoke(t, input, true)
	if len(r.Results) != maxRecords {
		t.Fatal("record boundary")
	}
}

package surface_test

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"strings"
	"testing"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

// Exact host result_json shape from crates/coglet-llm/src/decide.rs:
// answers + usage; no request id, ordinal score and integer millionths.
const recordedScoreHost = `{"answers":{"urgency":{"kind":"score","score":1,"probabilities":{"later":800000,"now":200000},"confidence":750000},"ready":{"kind":"noul","noul":900000},"route":{"kind":"choice","choice":"hold","probabilities":{"hold":1000000,"send":0},"confidence":1000000}},"usage":{"input_tokens":42,"cost_microunits":3}}`

func recordedScale(t *testing.T, labels ...string) surface.ScoreScale {
	t.Helper()
	s, err := surface.NewScoreScale(labels)
	if err != nil {
		t.Fatal(err)
	}
	return s
}

func TestRecordedScoreHostFixtureAndPolicy(t *testing.T) {
	labels := []string{"later", "now"}
	s := recordedScale(t, labels...)
	data := []byte(recordedScoreHost)
	before := bytes.Clone(data)
	got := s.SelectRecordedScore(data, "urgency", nil, 750000)
	ordinal, label, ok := got.Level()
	if !ok || ordinal != 1 || label != "now" || got.Reason() != surface.DecisionSelected {
		t.Fatalf("ordinal independent of argmax, confidence equality: %v %q %v %v", ordinal, label, ok, got.Reason())
	}
	if !bytes.Equal(data, before) || strings.Join(labels, ",") != "later,now" {
		t.Fatal("changed caller input")
	}
	for _, tc := range []struct {
		name      string
		data      []byte
		err       error
		threshold surface.Millionths
		want      surface.DecisionReason
	}{
		{"low", data, nil, 750001, surface.DecisionLowConfidence},
		{"backend", data, errors.New("offline backend failure"), 0, surface.DecisionBackendError},
		{"backend precedes malformed", nil, errors.New("failure"), 0, surface.DecisionBackendError},
		{"threshold", data, nil, 1000001, surface.DecisionInvalidThreshold},
		{"negative threshold", data, nil, -1, surface.DecisionInvalidThreshold},
	} {
		t.Run(tc.name, func(t *testing.T) {
			r := s.SelectRecordedScore(tc.data, "urgency", tc.err, tc.threshold)
			if r.Reason() != tc.want {
				t.Fatalf("got %v want %v", r.Reason(), tc.want)
			}
			if _, _, ok := r.Level(); ok {
				t.Fatal("refusal exposed selection")
			}
		})
	}
	var zero surface.ScoreScale
	if r := zero.SelectRecordedScore(data, "urgency", nil, 0); r.Reason() != surface.DecisionInvalidMenu {
		t.Fatal(r.Reason())
	}
}

func TestRecordedScoreMalformedRefusal(t *testing.T) {
	s := recordedScale(t, "later", "now")
	mutate := func(old, new string) string { return strings.Replace(recordedScoreHost, old, new, 1) }
	cases := map[string]string{
		"empty": "", "nil": "null", "array": "[]", "truncated": recordedScoreHost[:40],
		"trailing object": recordedScoreHost + `{}`, "trailing garbage": recordedScoreHost + `x`,
		"unknown root":            mutate(`"answers":`, `"request_id":"not-correlated","answers":`),
		"missing usage":           `{"answers":{"urgency":{"kind":"score","score":1,"probabilities":{"later":800000,"now":200000},"confidence":750000}}}`,
		"null usage":              mutate(`{"input_tokens":42,"cost_microunits":3}`, `null`),
		"missing tokens":          mutate(`"input_tokens":42,`, ``),
		"unknown usage":           mutate(`"input_tokens":42`, `"other":1,"input_tokens":42`),
		"token bool":              mutate(`"input_tokens":42`, `"input_tokens":true`),
		"token overflow":          mutate(`"input_tokens":42`, `"input_tokens":18446744073709551616`),
		"float usage":             mutate(`"cost_microunits":3`, `"cost_microunits":3.0`),
		"unknown selected":        mutate(`"score":1`, `"score":1,"other":0`),
		"missing ordinal":         mutate(`"score":1,`, ``),
		"missing confidence":      mutate(`,"confidence":750000`, ``),
		"missing distribution":    mutate(`"probabilities":{"later":800000,"now":200000},`, ``),
		"missing kind":            mutate(`"kind":"score",`, ``),
		"wrong kind":              mutate(`"kind":"score"`, `"kind":"choice"`),
		"score negative":          mutate(`"score":1`, `"score":-1`),
		"score negative zero":     mutate(`"score":1`, `"score":-0`),
		"score bool":              mutate(`"score":1`, `"score":true`),
		"score float":             mutate(`"score":1`, `"score":1.0`),
		"score exponent":          mutate(`"score":1`, `"score":1e0`),
		"score string":            mutate(`"score":1`, `"score":"1"`),
		"score null":              mutate(`"score":1`, `"score":null`),
		"score outside scale":     mutate(`"score":1`, `"score":2`),
		"score 255":               mutate(`"score":1`, `"score":255`),
		"infinite":                mutate(`"score":1`, `"score":1e999`),
		"nan":                     mutate(`"score":1`, `"score":NaN`),
		"confidence over":         mutate(`"confidence":750000`, `"confidence":1000001`),
		"confidence float":        mutate(`"confidence":750000`, `"confidence":750000.0`),
		"probability over":        mutate(`"later":800000`, `"later":1000001`),
		"probability negative":    mutate(`"later":800000`, `"later":-1`),
		"probability bool":        mutate(`"later":800000`, `"later":false`),
		"probability float":       mutate(`"later":800000`, `"later":800000.0`),
		"wrong sum":               mutate(`"later":800000`, `"later":799999`),
		"missing label":           mutate(`"later":800000,`, ``),
		"extra label":             mutate(`"later":800000`, `"extra":0,"later":800000`),
		"wrong label":             mutate(`"later":800000`, `"Later":800000`),
		"duplicate root":          mutate(`"answers":`, `"usage":{},"answers":`),
		"duplicate selected":      mutate(`"score":1`, `"score":0,"score":1`),
		"escaped duplicate":       mutate(`"score":1`, `"scor\u0065":0,"score":1`),
		"duplicate label":         mutate(`"later":800000`, `"later":0,"later":800000`),
		"duplicate answer":        mutate(`"urgency":`, `"urgency":{},"urgency":`),
		"duplicate usage":         mutate(`"input_tokens":42`, `"input_tokens":0,"input_tokens":42`),
		"duplicate unrelated":     mutate(`"noul":900000`, `"noul":0,"noul":900000`),
		"invalid utf8":            mutate(`later`, string([]byte{0xff})),
		"unpaired high surrogate": mutate(`later`, `\ud800`),
		"unpaired low surrogate":  mutate(`later`, `\udc00`),
		"overlong key":            mutate(`later`, strings.Repeat("x", 1025)),
		"overlong escaped key":    mutate(`later`, strings.Repeat(`\u0061`, 1025)),
		"oversized":               strings.Repeat(" ", surface.RecordedScoreMaxBytes+1),
		"deep unrelated":          mutate(`{"kind":"noul","noul":900000}`, strings.Repeat(`{"a":`, 10)+`0`+strings.Repeat(`}`, 10)),
	}
	for name, data := range cases {
		t.Run(name, func(t *testing.T) {
			r := s.SelectRecordedScore([]byte(data), "urgency", nil, 0)
			if r.Reason() != surface.DecisionInvalidAnswer {
				t.Fatalf("got %v", r.Reason())
			}
			if _, _, ok := r.Level(); ok {
				t.Fatal("invalid answer exposed selection")
			}
		})
	}
	for _, name := range []string{"", "absent", "ready", "route", strings.Repeat("x", 1025), string([]byte{0xff})} {
		if r := s.SelectRecordedScore([]byte(recordedScoreHost), name, nil, 0); r.Reason() != surface.DecisionInvalidAnswer {
			t.Fatalf("name %q: %v", name, r.Reason())
		}
	}
}

func recordedScoreFixture(labels []string, score int, probability func(int) int) []byte {
	p := make(map[string]int, len(labels))
	for i, label := range labels {
		p[label] = probability(i)
	}
	b, _ := json.Marshal(map[string]any{"answers": map[string]any{"q": map[string]any{"kind": "score", "score": score, "probabilities": p, "confidence": 1000000}}, "usage": map[string]uint64{"input_tokens": 18446744073709551615, "cost_microunits": 9007199254740993}})
	return b
}

func TestRecordedScoreLevelsUnicodeTiesAndBounds(t *testing.T) {
	for _, labels := range [][]string{{"é", "e\u0301"}, {"😀", "危険"}, {strings.Repeat("x", 1024), "y"}} {
		s := recordedScale(t, labels...)
		b := recordedScoreFixture(labels, 1, func(int) int { return 500000 })
		r := s.SelectRecordedScore(b, "q", nil, 1000000)
		if n, label, ok := r.Level(); !ok || n != 1 || label != labels[1] {
			t.Fatalf("tie/order: %v %q %v", n, label, ok)
		}
	}
	labels := make([]string, 255)
	for i := range labels {
		labels[i] = fmt.Sprintf("level-%03d", 254-i)
	}
	s := recordedScale(t, labels...)
	b := recordedScoreFixture(labels, 254, func(i int) int {
		if i == 0 {
			return 1000000
		}
		return 0
	})
	if n, label, ok := s.SelectRecordedScore(b, "q", nil, 0).Level(); !ok || n != 254 || label != labels[254] {
		t.Fatal("255-level ordinal/order")
	}
	// The byte boundary is inclusive; whitespace does not alter a host result.
	padded := append(bytes.Clone(b), bytes.Repeat([]byte(" "), surface.RecordedScoreMaxBytes-len(b))...)
	if _, _, ok := s.SelectRecordedScore(padded, "q", nil, 0).Level(); !ok {
		t.Fatal("exact byte bound refused")
	}
	if r := s.SelectRecordedScore(append(padded, ' '), "q", nil, 0); r.Reason() != surface.DecisionInvalidAnswer {
		t.Fatal("over byte bound accepted")
	}
	// A surrogate pair is the same exact label, not replacement characters.
	u := recordedScale(t, "😀", "x")
	b = []byte(`{"answers":{"q":{"kind":"score","score":0,"confidence":1000000,"probabilities":{"\ud83d\ude00":1000000,"x":0}}},"usage":{"input_tokens":0,"cost_microunits":0}}`)
	if _, label, ok := u.SelectRecordedScore(b, "q", nil, 0).Level(); !ok || label != "😀" {
		t.Fatal("valid surrogate pair refused")
	}
	// Objects are bounded before map growth, even in unrelated answers.
	for _, count := range []int{64, 65, 256} {
		answers := []string{`"q":{"kind":"score","score":0,"confidence":1000000,"probabilities":{"a":1000000,"b":0}}`}
		for i := 1; i < count; i++ {
			answers = append(answers, fmt.Sprintf(`"n%d":{"kind":"noul","noul":0}`, i))
		}
		b = []byte(`{"answers":{` + strings.Join(answers, ",") + `},"usage":{"input_tokens":0,"cost_microunits":0}}`)
		r := recordedScale(t, "a", "b").SelectRecordedScore(b, "q", nil, 0)
		if (r.Reason() == surface.DecisionSelected) != (count == 64) {
			t.Fatalf("answer count %d: %v", count, r.Reason())
		}
	}
}

func ExampleScoreScale_SelectRecordedScore() {
	// Offline fixture explicitly supplied by this program, not journal discovery.
	result := []byte(`{"answers":{"urgency":{"kind":"score","score":1,"probabilities":{"later":500000,"now":500000},"confidence":750000}},"usage":{"input_tokens":42,"cost_microunits":3}}`)
	scale, err := surface.NewScoreScale([]string{"later", "now"})
	if err != nil {
		panic(err)
	}
	// Before calling: correlate the original request and ordered levels, check
	// freshness and legal use. This host payload cannot establish those facts.
	selection := scale.SelectRecordedScore(result, "urgency", nil, 750000)
	if ordinal, label, ok := selection.Level(); ok {
		fmt.Println(ordinal, label) // Inform local policy; does not grant effects.
	} else {
		fmt.Println("fallback:", selection.Reason())
	}
	// Output: 1 now
}

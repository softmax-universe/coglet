package surface_test

import (
	"bytes"
	_ "embed"
	"encoding/json"
	"errors"
	"fmt"
	"reflect"
	"strings"
	"testing"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

// This is result_json's real host shape, not provider evidence.
//
//go:embed testdata/recorded_choice.json
var recordedChoice []byte

func TestRecordedChoiceReplayAndIdentity(t *testing.T) {
	type move struct{ name string }
	left, wait := &move{"left"}, &move{"wait"}
	candidates := []surface.Candidate[*move]{{Label: "left", Value: left}, {Label: "wait", Value: wait}}
	menu, err := surface.NewDecisionMenu(candidates)
	if err != nil {
		t.Fatal(err)
	}
	before := bytes.Clone(recordedChoice)
	original := append([]surface.Candidate[*move](nil), candidates...)
	for i := 0; i < 10; i++ {
		s := menu.SelectRecordedChoice(recordedChoice, "move", nil, 900_000)
		if v, ok := s.Candidate(); !ok || v != wait || s.Reason() != surface.DecisionSelected {
			t.Fatalf("replay %d: %v", i, s.Reason())
		}
	}
	if !bytes.Equal(before, recordedChoice) || !reflect.DeepEqual(original, candidates) {
		t.Fatal("mutated input")
	}
}

func TestRecordedChoiceHostNegatives(t *testing.T) {
	menu, _ := surface.NewDecisionMenu([]surface.Candidate[int]{{Label: "left", Value: 1}, {Label: "wait", Value: 2}})
	replace := func(old, new string) string { return strings.Replace(string(recordedChoice), old, new, 1) }
	cases := map[string]string{
		"missing kind":       replace(`"kind":"choice",`, ``),
		"wrong kind":         replace(`"kind":"choice"`, `"kind":"score"`),
		"null kind":          replace(`"kind":"choice"`, `"kind":null`),
		"missing answer":     replace(`"move"`, `"other"`),
		"extra answer":       replace(`"answers":{`, `"answers":{"other":{},`),
		"duplicate answer":   replace(`"answers":{`, `"answers":{"move":{},`),
		"escaped duplicate":  replace(`"answers":{`, `"answers":{"m\u006fve":{},`),
		"duplicate label":    replace(`"left":250000`, `"left":0,"left":250000`),
		"missing label":      replace(`"left":250000,`, ``),
		"extra label":        replace(`"left":250000`, `"alien":0,"left":250000`),
		"wrong label":        replace(`"left":250000`, `"alien":250000`),
		"unoffered":          replace(`"choice":"wait"`, `"choice":"alien"`),
		"missing choice":     replace(`"choice":"wait",`, ``),
		"null choice":        replace(`"choice":"wait"`, `"choice":null`),
		"sum short":          replace(`750000`, `749999`),
		"sum excess":         replace(`750000`, `750001`),
		"no distribution":    replace(`"probabilities":{"left":250000,"wait":750000}`, `"probabilities":null`),
		"missing confidence": replace(`,"confidence":900000`, ``),
		"extra field":        replace(`"kind":"choice"`, `"kind":"choice","score":1`),
		"usage missing":      replace(`"usage":{"cost_microunits":0,"input_tokens":0}`, `"usage":{}`),
		"usage overflow":     replace(`"input_tokens":0`, `"input_tokens":18446744073709551616`),
		"usage negative":     replace(`"input_tokens":0`, `"input_tokens":-1`),
		"usage null":         replace(`"input_tokens":0`, `"input_tokens":null`),
		"trailing":           string(recordedChoice) + `{}`,
		"empty":              "", "null": "null", "array": "[]",
	}
	for _, n := range []string{"-1", "1000001", "0.25", "250000.0", "25e4", "NaN", "Infinity", "1e999", "null", `"250000"`} {
		cases["probability "+n] = replace(`250000`, n)
		cases["confidence "+n] = replace(`900000`, n)
	}
	for name, raw := range cases {
		t.Run(name, func(t *testing.T) {
			s := menu.SelectRecordedChoice([]byte(raw), "move", nil, 0)
			if v, ok := s.Candidate(); ok || v != 0 || s.Reason() != surface.DecisionInvalidAnswer {
				t.Fatalf("accepted malformed recording: %v", s.Reason())
			}
		})
	}
}

func TestRecordedChoiceRoutingAndBounds(t *testing.T) {
	menu, _ := surface.NewDecisionMenu([]surface.Candidate[int]{{Label: "left", Value: 1}, {Label: "wait", Value: 2}})
	for _, tt := range []struct {
		threshold surface.Millionths
		want      surface.DecisionReason
	}{
		{899999, surface.DecisionSelected}, {900000, surface.DecisionSelected}, {900001, surface.DecisionLowConfidence},
		{-1, surface.DecisionInvalidThreshold}, {1000001, surface.DecisionInvalidThreshold},
	} {
		if s := menu.SelectRecordedChoice(recordedChoice, "move", nil, tt.threshold); s.Reason() != tt.want {
			t.Fatal(tt, s.Reason())
		}
	}
	if s := menu.SelectRecordedChoice(recordedChoice, "move", errors.New("backend failure"), 0); s.Reason() != surface.DecisionBackendError {
		t.Fatal(s.Reason())
	}
	var zero surface.DecisionMenu[int]
	if s := zero.SelectRecordedChoice(recordedChoice, "move", nil, 0); s.Reason() != surface.DecisionInvalidMenu {
		t.Fatal(s.Reason())
	}
	for _, q := range []string{"", "other", strings.Repeat("é", 129), string([]byte{255})} {
		if s := menu.SelectRecordedChoice(recordedChoice, q, nil, 0); s.Reason() != surface.DecisionInvalidAnswer {
			t.Fatal(q, s.Reason())
		}
	}
	if s := menu.SelectRecordedChoice(bytes.Repeat([]byte(" "), 1048577), "move", nil, 0); s.Reason() != surface.DecisionInvalidAnswer {
		t.Fatal(s.Reason())
	}
}

func hostChoice(labels []string, choice string, probs map[string]int, confidence int) []byte {
	raw, err := json.Marshal(map[string]any{"answers": map[string]any{"move": map[string]any{"kind": "choice", "choice": choice, "probabilities": probs, "confidence": confidence}}, "usage": map[string]uint64{"input_tokens": 0, "cost_microunits": 0}})
	if err != nil {
		panic(err)
	}
	return raw
}

func TestRecordedChoiceUnicodeAnd255Options(t *testing.T) {
	for _, n := range []int{2, 255} {
		cs := make([]surface.Candidate[int], n)
		ps := make(map[string]int, n)
		labels := make([]string, n)
		for i := range cs {
			labels[i] = fmt.Sprintf("é🚀%d", i)
			cs[i] = surface.Candidate[int]{Label: labels[i], Value: i}
			ps[labels[i]] = 0
		}
		ps[labels[n-1]] = 1000000
		m, err := surface.NewDecisionMenu(cs)
		if err != nil {
			t.Fatal(err)
		}
		raw := hostChoice(labels, labels[n-1], ps, 1000000)
		if v, ok := m.SelectRecordedChoice(raw, "move", nil, 1000000).Candidate(); !ok || v != n-1 {
			t.Fatal(n, v, ok)
		}
	}
	// Exactly 1024 UTF-8 bytes is legal, 1026 is not.
	label := strings.Repeat("é", 512)
	m, err := surface.NewDecisionMenu([]surface.Candidate[int]{{Label: label, Value: 7}, {Label: "wait", Value: 8}})
	if err != nil {
		t.Fatal(err)
	}
	raw := hostChoice(nil, label, map[string]int{label: 333333, "wait": 666667}, 0)
	if v, ok := m.SelectRecordedChoice(raw, "move", nil, 0).Candidate(); !ok || v != 7 {
		t.Fatal(v, ok)
	}
	if _, err := surface.NewDecisionMenu([]surface.Candidate[int]{{Label: label + "é"}, {Label: "wait"}}); err == nil {
		t.Fatal("accepted >1024 bytes")
	}
	// Composed/decomposed Unicode labels remain distinct, with no normalization.
	cs := []surface.Candidate[int]{{Label: "é", Value: 1}, {Label: "e\u0301", Value: 2}}
	m, _ = surface.NewDecisionMenu(cs)
	raw = hostChoice(nil, "e\u0301", map[string]int{"é": 500000, "e\u0301": 500000}, 1000000)
	if v, ok := m.SelectRecordedChoice(raw, "move", nil, 0).Candidate(); !ok || v != 2 {
		t.Fatal(v, ok)
	}
}

func TestRecordedChoiceRejectsLossyJSONStrings(t *testing.T) {
	m, _ := surface.NewDecisionMenu([]surface.Candidate[int]{{Label: "�", Value: 1}, {Label: "🚀", Value: 2}})
	for _, label := range []string{`\ud800`, `\udfff`, string([]byte{255})} {
		raw := []byte(`{"answers":{"move":{"kind":"choice","choice":"` + label + `","probabilities":{"�":1000000,"🚀":0},"confidence":1000000}},"usage":{"input_tokens":0,"cost_microunits":0}}`)
		if _, ok := m.SelectRecordedChoice(raw, "move", nil, 0).Candidate(); ok {
			t.Fatal("accepted lossy label")
		}
	}
	raw := []byte(`{"answers":{"move":{"kind":"choice","choice":"\ud83d\ude80","probabilities":{"�":0,"\ud83d\ude80":1000000},"confidence":1000000}},"usage":{"input_tokens":0,"cost_microunits":0}}`)
	if v, ok := m.SelectRecordedChoice(raw, "move", nil, 0).Candidate(); !ok || v != 2 {
		t.Fatal(v, ok)
	}
}

func ExampleDecisionMenu_SelectRecordedChoice() {
	type move struct{ name string }
	left, wait := &move{"left"}, &move{"wait"}
	menu, err := surface.NewDecisionMenu([]surface.Candidate[*move]{{Label: "left", Value: left}, {Label: "wait", Value: wait}})
	if err != nil {
		fmt.Println("invalid menu")
		return
	}
	// Embedded offline fixture is the host Journal's result_json format, not a
	// provider call or evidence. The adapter performs no file/network IO.
	selection := menu.SelectRecordedChoice(recordedChoice, "move", nil, 900000)
	if candidate, ok := selection.Candidate(); ok {
		// Recheck freshness, legality, grants and effect checks before execution.
		fmt.Println(candidate == wait, candidate.name)
	} else {
		fmt.Println("explicit escalation:", selection.Reason())
	}
	// Output: true wait
}

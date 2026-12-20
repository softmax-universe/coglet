package surface_test

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

func calibrationFixture() ([]surface.CalibrationChoice[int], []surface.CalibrationScore) {
	menu, _ := surface.NewDecisionMenu([]surface.Candidate[int]{{Label: "a", Value: 1}, {Label: "b", Value: 2}})
	scale, _ := surface.NewScoreScale([]string{"low", "high"})
	return []surface.CalibrationChoice[int]{{DecisionID: "a", Question: "route.v1", Menu: menu,
			Answer: &surface.ChoiceAnswer{Choice: "b", Confidence: 800000, Probabilities: map[string]surface.Millionths{"a": 900000, "b": 100000}}}},
		[]surface.CalibrationScore{{DecisionID: "b", Question: "route.v1", Scale: scale,
			Answer: &surface.ScoreAnswer{Score: 0, Confidence: 850000, Probabilities: map[string]surface.Millionths{"low": 500000, "high": 500000}}}}
}

func TestCalibrationValidChoiceAndScoreKeepReportedConfidence(t *testing.T) {
	for _, confidence := range []surface.Millionths{0, 1, 499999, 800000, 850000, 1000000} {
		choices, scores := calibrationFixture()
		choices[0].Answer.Confidence = confidence
		scores[0].Answer.Confidence = confidence
		data, err := surface.CollectCalibrationRecords(choices, scores)
		if err != nil {
			t.Fatal(err)
		}
		for _, line := range bytes.Split(bytes.TrimSpace(data), []byte{'\n'}) {
			var row struct {
				Confidence surface.Millionths `json:"confidence_millionths"`
			}
			if err := json.Unmarshal(line, &row); err != nil || row.Confidence != confidence {
				t.Fatalf("reported confidence lost: %s %v", line, err)
			}
		}
	}
}

func TestCalibrationExactExistingCalibrationSchema(t *testing.T) {
	choices, scores := calibrationFixture()
	data, err := surface.CollectCalibrationRecords(choices, scores)
	want := "{\"decision_id\":\"a\",\"question\":\"route.v1\",\"confidence_millionths\":800000}\n" +
		"{\"decision_id\":\"b\",\"question\":\"route.v1\",\"confidence_millionths\":850000}\n"
	if err != nil || string(data) != want {
		t.Fatalf("%s %v", data, err)
	}
	empty, err := surface.CollectCalibrationRecords[int](nil, nil)
	if err != nil || len(empty) != 0 {
		t.Fatalf("empty: %q %v", empty, err)
	}
	one, err := surface.CollectCalibrationRecords[int](nil, scores)
	if err != nil || bytes.Count(one, []byte{'\n'}) != 1 {
		t.Fatalf("score only: %q %v", one, err)
	}
}

func TestCalibrationLateRefusalIsAtomic(t *testing.T) {
	cases := map[string]func(*surface.CalibrationScore){
		"nil":                 func(s *surface.CalibrationScore) { s.Answer = nil },
		"backend":             func(s *surface.CalibrationScore) { s.BackendErr = errors.New("private backend diagnostic") },
		"scale":               func(s *surface.CalibrationScore) { s.Scale = surface.ScoreScale{} },
		"ordinal":             func(s *surface.CalibrationScore) { s.Answer.Score = 2 },
		"negative ordinal":    func(s *surface.CalibrationScore) { s.Answer.Score = -1 },
		"confidence":          func(s *surface.CalibrationScore) { s.Answer.Confidence = 1000001 },
		"negative confidence": func(s *surface.CalibrationScore) { s.Answer.Confidence = -1 },
		"sum":                 func(s *surface.CalibrationScore) { s.Answer.Probabilities["low"]-- },
		"labels": func(s *surface.CalibrationScore) {
			delete(s.Answer.Probabilities, "low")
			s.Answer.Probabilities["other"] = 500000
		},
		"duplicate across kinds": func(s *surface.CalibrationScore) { s.DecisionID = "a"; s.Question = "other.v2" },
		"empty id":               func(s *surface.CalibrationScore) { s.DecisionID = "" },
		"empty question":         func(s *surface.CalibrationScore) { s.Question = "" },
		"long id":                func(s *surface.CalibrationScore) { s.DecisionID = strings.Repeat("x", 257) },
		"long question":          func(s *surface.CalibrationScore) { s.Question = strings.Repeat("😀", 257) },
		"utf8":                   func(s *surface.CalibrationScore) { s.Question = string([]byte{0xff}) },
		"surrogate":              func(s *surface.CalibrationScore) { s.DecisionID = string([]byte{0xed, 0xa0, 0x80}) },
	}
	for name, mutate := range cases {
		t.Run(name, func(t *testing.T) {
			choices, scores := calibrationFixture()
			mutate(&scores[0])
			out, err := surface.CollectCalibrationRecords(choices, scores)
			if err == nil || out != nil || strings.Contains(err.Error(), "private") {
				t.Fatalf("partial/refusal leak: %q %v", out, err)
			}
		})
	}
	for name, mutate := range map[string]func(*surface.CalibrationChoice[int]){
		"nil":     func(c *surface.CalibrationChoice[int]) { c.Answer = nil },
		"menu":    func(c *surface.CalibrationChoice[int]) { c.Menu = surface.DecisionMenu[int]{} },
		"choice":  func(c *surface.CalibrationChoice[int]) { c.Answer.Choice = "unknown" },
		"backend": func(c *surface.CalibrationChoice[int]) { c.BackendErr = errors.New("backend") },
		"sum":     func(c *surface.CalibrationChoice[int]) { c.Answer.Probabilities["a"]-- },
	} {
		t.Run("choice/"+name, func(t *testing.T) {
			choices, _ := calibrationFixture()
			bad, _ := calibrationFixture()
			bad[0].DecisionID = "late"
			mutate(&bad[0])
			out, err := surface.CollectCalibrationRecords(append(choices, bad...), nil)
			if err == nil || out != nil {
				t.Fatalf("%q %v", out, err)
			}
		})
	}
}

func TestCalibrationBoundsAndExactIdentities(t *testing.T) {
	choices, scores := calibrationFixture()
	choices[0].DecisionID = strings.Repeat("😀", 256)
	choices[0].Question = strings.Repeat("\x00", 256)
	out, err := surface.CollectCalibrationRecords(choices, scores)
	if err != nil || !json.Valid(bytes.Split(out, []byte{'\n'})[1]) {
		t.Fatalf("scalar boundary: %q %v", out, err)
	}
	choices, scores = calibrationFixture()
	choices = append(choices, choices[0])
	if out, err := surface.CollectCalibrationRecords(choices, nil); err == nil || out != nil {
		t.Fatal("duplicate Choice accepted")
	}
	scores = append(scores, scores[0])
	if out, err := surface.CollectCalibrationRecords[int](nil, scores); err == nil || out != nil {
		t.Fatal("duplicate Score accepted")
	}
	choices, _ = calibrationFixture()
	many := make([]surface.CalibrationChoice[int], surface.CalibrationMaxRecords)
	for i := range many {
		many[i] = choices[0]
		many[i].DecisionID = fmt.Sprint(i)
	}
	if out, err := surface.CollectCalibrationRecords(many, nil); err != nil || len(out) == 0 {
		t.Fatalf("exact records: %v", err)
	}
	if out, err := surface.CollectCalibrationRecords(append(many, choices[0]), nil); err == nil || out != nil {
		t.Fatal("record overflow")
	}
	_, scores = calibrationFixture()
	if out, err := surface.CollectCalibrationRecords(many, scores); err == nil || out != nil {
		t.Fatal("combined overflow")
	}
	for i := range many {
		many[i].Question = strings.Repeat("\x00", 256)
	}
	if out, err := surface.CollectCalibrationRecords(many, nil); err == nil || out != nil {
		t.Fatal("escaped output overflow")
	}
	// No normalization, trimming or case folding; distinct scalar sequences stay distinct.
	for i, id := range []string{"é", "e\u0301", "A", "a", " "} {
		many[i].DecisionID = id
		many[i].Question = "v1"
	}
	if _, err := surface.CollectCalibrationRecords(many[:5], nil); err != nil {
		t.Fatal(err)
	}
}

func TestCalibrationReplayOrderAndEffectIsolation(t *testing.T) {
	calls := 0
	menu, _ := surface.NewDecisionMenu([]surface.Candidate[func()]{{Label: "a", Value: func() { calls++ }}, {Label: "b", Value: func() { calls++ }}})
	choices, scores := calibrationFixture()
	cs := []surface.CalibrationChoice[func()]{{DecisionID: "z", Question: "v1", Menu: menu, Answer: choices[0].Answer}, {DecisionID: "a", Question: "v1", Menu: menu, Answer: choices[0].Answer}}
	before, _ := json.Marshal(cs[0].Answer)
	got, err := surface.CollectCalibrationRecords(cs, scores)
	if err != nil {
		t.Fatal(err)
	}
	cs[0], cs[1] = cs[1], cs[0]
	again, err := surface.CollectCalibrationRecords(cs, scores)
	after, _ := json.Marshal(cs[0].Answer)
	if err != nil || !bytes.Equal(got, again) || !bytes.Equal(before, after) || calls != 0 {
		t.Fatal("replay/mutation/effect failure")
	}
	cs[0].Answer.Confidence = 0
	if bytes.Equal(got, mustCalibration(t, cs, scores)) {
		t.Fatal("new call ignored changed input")
	}
	if !bytes.Contains(got, []byte("800000")) {
		t.Fatal("output retained mutable input")
	}
}

func mustCalibration[T any](t *testing.T, c []surface.CalibrationChoice[T], s []surface.CalibrationScore) []byte {
	t.Helper()
	out, err := surface.CollectCalibrationRecords(c, s)
	if err != nil {
		t.Fatal(err)
	}
	return out
}

func calibrationReport(t *testing.T, decisions []byte, outcomes string) map[string]any {
	t.Helper()
	// Only this isolated, synthetic fixture is written by the test, never the collector.
	dir := t.TempDir()
	d, o := filepath.Join(dir, "decisions.jsonl"), filepath.Join(dir, "outcomes.jsonl")
	if err := os.WriteFile(d, decisions, 0600); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(o, []byte(outcomes), 0600); err != nil {
		t.Fatal(err)
	}
	cmd := exec.Command("python3", "-B", "-m", "tools.offline", "decision", "calibration", "--decisions", d, "--outcomes", o)
	cmd.Dir = "../.."
	output, err := cmd.CombinedOutput()
	if err != nil {
		t.Fatalf("existing offline CLI: %v\n%s", err, output)
	}
	var report map[string]any
	if err := json.Unmarshal(output, &report); err != nil {
		t.Fatal(err)
	}
	unchanged, err := os.ReadFile(d)
	if err != nil || !bytes.Equal(unchanged, decisions) {
		t.Fatal("CLI mutated decisions")
	}
	return report["questions"].([]any)[0].(map[string]any)
}

const calibrationOutcomes = "{\"decision_id\":\"a\",\"question\":\"route.v1\",\"correct\":true}\n{\"decision_id\":\"b\",\"question\":\"route.v1\",\"correct\":false}\n"

func TestCalibrationOutputConsumedByExistingReport(t *testing.T) {
	choices, scores := calibrationFixture()
	report := calibrationReport(t, mustCalibration(t, choices, scores), calibrationOutcomes)
	bin := report["bins"].([]any)[8].(map[string]any)
	for key, want := range map[string]float64{"mean_confidence_millionths": 825000, "observed_accuracy_millionths": 500000, "calibration_error_millionths": 325000, "coverage_millionths": 1000000} {
		if bin[key] != want {
			t.Fatalf("%s: got %v want %v", key, bin[key], want)
		}
	}
	t.Logf("existing CLI bin: mean=%v accuracy=%v error=%v", bin["mean_confidence_millionths"], bin["observed_accuracy_millionths"], bin["calibration_error_millionths"])
}

func TestCalibrationMissingOutcomesRemainUnknown(t *testing.T) {
	choices, scores := calibrationFixture()
	unknown := choices[0]
	unknown.DecisionID = "c"
	answer := *unknown.Answer
	answer.Confidence = 890000
	unknown.Answer = &answer
	choices = append(choices, unknown)
	data := mustCalibration(t, choices, scores)
	report := calibrationReport(t, data, calibrationOutcomes)
	bin := report["bins"].([]any)[8].(map[string]any)
	if bin["coverage_millionths"] != float64(666667) || bin["observed_accuracy_millionths"] != float64(500000) || bin["mean_confidence_millionths"] != float64(825000) || bin["calibration_error_millionths"] != float64(325000) {
		t.Fatalf("unknown counted as incorrect: %v", bin)
	}
	nullReport := calibrationReport(t, data, calibrationOutcomes+"{\"decision_id\":\"c\",\"question\":\"route.v1\",\"correct\":null}\n")
	if !reflect.DeepEqual(report, nullReport) {
		t.Fatal("null and missing differ")
	}
	unlabeled := calibrationReport(t, data, "")
	if unlabeled["coverage_millionths"] != float64(0) || unlabeled["observed_accuracy_millionths"] != nil || unlabeled["expected_calibration_error_millionths"] != nil {
		t.Fatalf("invented accuracy: %v", unlabeled)
	}
	t.Logf("missing outcome: coverage=%v accuracy=%v; entirely unlabeled accuracy=%v", bin["coverage_millionths"], bin["observed_accuracy_millionths"], unlabeled["observed_accuracy_millionths"])
}

func ExampleCollectCalibrationRecords() {
	menu, _ := surface.NewDecisionMenu([]surface.Candidate[string]{{Label: "wait", Value: "caller-owned wait"}, {Label: "move", Value: "caller-owned move"}})
	data, err := surface.CollectCalibrationRecords([]surface.CalibrationChoice[string]{{
		DecisionID: "call-1/route", Question: "example.route.v1", Menu: menu,
		Answer: &surface.ChoiceAnswer{Choice: "wait", Probabilities: map[string]surface.Millionths{"wait": 300000, "move": 700000}, Confidence: 800000},
	}}, nil)
	if err != nil {
		panic(err)
	}
	fmt.Print(string(data))
	// Output: {"decision_id":"call-1/route","question":"example.route.v1","confidence_millionths":800000}
}

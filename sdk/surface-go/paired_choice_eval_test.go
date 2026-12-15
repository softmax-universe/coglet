package surface

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"os/exec"
	"reflect"
	"strings"
	"testing"
)

func pairedMenu(t *testing.T, labels ...string) DecisionMenu[int] {
	t.Helper()
	candidates := make([]Candidate[int], len(labels))
	for i, label := range labels {
		candidates[i] = Candidate[int]{Label: label, Value: i}
	}
	menu, err := NewDecisionMenu(candidates)
	if err != nil {
		t.Fatal(err)
	}
	return menu
}

func pairedAnswer(labels []string, choice string) *ChoiceAnswer {
	probabilities := make(map[string]Millionths, len(labels))
	for _, label := range labels {
		probabilities[label] = 0
	}
	probabilities[choice] = 1_000_000
	return &ChoiceAnswer{Choice: choice, Probabilities: probabilities, Confidence: 0}
}

func TestPairedChoiceUsesSameCaseAndExactlyReversedLabels(t *testing.T) {
	snapshot := &struct{ State string }{"frozen"}
	menu := pairedMenu(t, "one", "two", "three")
	calls := 0
	var retained []string
	records, err := PairedChoice("case", snapshot, menu, "two", func(got *struct{ State string }, labels []string) (*ChoiceAnswer, error) {
		if got != snapshot || got.State != "frozen" {
			t.Fatal("snapshot changed")
		}
		want := [][]string{{"one", "two", "three"}, {"three", "two", "one"}}[calls]
		if !reflect.DeepEqual(labels, want) {
			t.Fatalf("labels = %q, want %q", labels, want)
		}
		if calls == 1 {
			retained[0] = "late mutation"
		}
		answer := pairedAnswer(labels, "two")
		retained = labels
		labels[0] = "mutated"
		calls++
		return answer, nil
	})
	if err != nil || calls != 2 || len(records) != 2 {
		t.Fatalf("calls=%d records=%v err=%v", calls, records, err)
	}
	if !reflect.DeepEqual(records[0].Candidates, menu.Labels()) || !reflect.DeepEqual(records[1].Candidates, []string{"three", "two", "one"}) {
		t.Fatal("callback mutation leaked")
	}
	records[0].Candidates[0] = "record mutation"
	if menu.Labels()[0] != "one" || records[1].Candidates[2] != "one" {
		t.Fatal("records alias menu/each other")
	}
	for _, record := range records {
		if record.CaseID != "case" || record.Expected != "two" || record.Choice != "two" {
			t.Fatal("case changed")
		}
	}
}

func TestPairedChoiceValidatesBothDistributionsBeforePublishing(t *testing.T) {
	mutations := map[string]func(*ChoiceAnswer){
		"missing":        func(a *ChoiceAnswer) { delete(a.Probabilities, "b") },
		"extra":          func(a *ChoiceAnswer) { a.Probabilities["x"] = 0 },
		"wrong sum":      func(a *ChoiceAnswer) { a.Probabilities["a"]-- },
		"negative":       func(a *ChoiceAnswer) { a.Probabilities["b"] = -1 },
		"over range":     func(a *ChoiceAnswer) { a.Probabilities["a"]++ },
		"unknown choice": func(a *ChoiceAnswer) { a.Choice = "x" },
		"bad confidence": func(a *ChoiceAnswer) { a.Confidence = 1_000_001 },
	}
	for name, mutate := range mutations {
		for _, badCall := range []int{1, 2} {
			t.Run(name+string(rune('0'+badCall)), func(t *testing.T) {
				calls := 0
				records, err := PairedChoice("case", 1, pairedMenu(t, "a", "b"), "a", func(_ int, labels []string) (*ChoiceAnswer, error) {
					calls++
					answer := pairedAnswer(labels, "a")
					if calls == badCall {
						mutate(answer)
					}
					return answer, nil
				})
				if err == nil || records != nil || calls != badCall {
					t.Fatalf("partial/unchecked pair: %v %v %d", records, err, calls)
				}
			})
		}
	}
}

func TestPairedChoiceFailureReturnsNoPartialPairAndDoesNotRetry(t *testing.T) {
	for _, badCall := range []int{1, 2} {
		for _, nilAnswer := range []bool{false, true} {
			calls := 0
			records, err := PairedChoice("case", 1, pairedMenu(t, "a", "b"), "a", func(_ int, labels []string) (*ChoiceAnswer, error) {
				calls++
				if calls == badCall {
					if nilAnswer {
						return nil, nil
					}
					return pairedAnswer(labels, "a"), errors.New("private backend details")
				}
				return pairedAnswer(labels, "a"), nil
			})
			if records != nil || err == nil || calls != badCall {
				t.Fatal("partial pair or retry")
			}
			if strings.Contains(err.Error(), "private") {
				t.Fatal("backend details leaked")
			}
		}
	}
}

func TestPairedChoicePreservesByteDistinctUnicodeLabels(t *testing.T) {
	labels := []string{"é", "e\u0301", "😀"}
	records, err := PairedChoice("例😀", 1, pairedMenu(t, labels...), labels[0], func(_ int, got []string) (*ChoiceAnswer, error) { return pairedAnswer(got, got[0]), nil })
	if err != nil {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(records[0].Candidates, labels) || records[0].Choice != "é" || records[1].Choice != "😀" || records[1].Candidates[1] != "e\u0301" {
		t.Fatal("identities normalized")
	}
}

func TestPairedChoicePreflightRefusesWithoutCallback(t *testing.T) {
	for _, test := range []struct {
		name, id, expected string
		menu               DecisionMenu[int]
	}{
		{"empty id", "", "a", pairedMenu(t, "a", "b")},
		{"invalid UTF8", "\xff", "a", pairedMenu(t, "a", "b")},
		{"long id", strings.Repeat("x", 257), "a", pairedMenu(t, "a", "b")},
		{"unknown expected", "case", "x", pairedMenu(t, "a", "b")},
		{"long label", "case", "a", pairedMenu(t, "a", strings.Repeat("x", 257))},
		{"zero menu", "case", "a", DecisionMenu[int]{}},
	} {
		t.Run(test.name, func(t *testing.T) {
			calls := 0
			records, err := PairedChoice(test.id, 1, test.menu, test.expected, func(_ int, _ []string) (*ChoiceAnswer, error) { calls++; return nil, nil })
			if err == nil || records != nil || calls != 0 {
				t.Fatal("invalid preflight invoked callback")
			}
		})
	}
	if records, err := PairedChoice("case", 1, pairedMenu(t, "a", "b"), "a", nil); err == nil || records != nil {
		t.Fatal("nil callback accepted")
	}
	// Valid individual labels can still exceed the reporter's encoded line cap.
	labels := make([]string, 255)
	for i := range labels {
		labels[i] = strings.Repeat("\x00", 250) + fmt.Sprintf("%03d", i)
	}
	_, err := PairedChoice("case", 1, pairedMenu(t, labels...), labels[0], func(_ int, _ []string) (*ChoiceAnswer, error) {
		t.Fatal("oversized record dispatched")
		return nil, nil
	})
	if err == nil {
		t.Fatal("oversized line accepted")
	}
}

func TestPairedChoiceRecordsMatchDecisionOrderContract(t *testing.T) {
	if _, err := exec.LookPath("python3"); err != nil {
		t.Fatal("python3 required for reporter contract test")
	}
	labels := []string{"é", "e\u0301", "😀"}
	records, err := PairedChoice(strings.Repeat("x", 256), 1, pairedMenu(t, labels...), labels[0], func(_ int, got []string) (*ChoiceAnswer, error) { return pairedAnswer(got, got[0]), nil })
	if err != nil {
		t.Fatal(err)
	}
	var input bytes.Buffer
	for _, record := range records {
		if err := json.NewEncoder(&input).Encode(record); err != nil {
			t.Fatal(err)
		}
	}
	cmd := exec.Command("python3", "-c", `import importlib.util,sys,json
spec=importlib.util.spec_from_file_location("report", "../../tools/decision-order/report.py")
m=importlib.util.module_from_spec(spec);spec.loader.exec_module(m)
print(json.dumps(m.report(sys.stdin.buffer)))`)
	cmd.Stdin = &input
	out, err := cmd.CombinedOutput()
	if err != nil {
		t.Fatalf("reporter rejected records: %v: %s", err, out)
	}
	var report struct {
		CaseCount   int                                  `json:"case_count"`
		RecordCount int                                  `json:"record_count"`
		Worse       struct{ Numerator, Denominator int } `json:"worse_order_accuracy"`
		Position    struct{ Numerator, Denominator int } `json:"position_following_count"`
	}
	if err := json.Unmarshal(out, &report); err != nil {
		t.Fatal(err)
	}
	if report.CaseCount != 1 || report.RecordCount != 2 || report.Worse.Numerator != 0 || report.Worse.Denominator != 1 || report.Position.Numerator != 1 || report.Position.Denominator != 1 {
		t.Fatalf("wrong report: %s", out)
	}
}

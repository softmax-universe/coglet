package surface_test

import (
	"encoding/json"
	"fmt"
	"os"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

func ExamplePairedChoice() {
	menu, _ := surface.NewDecisionMenu([]surface.Candidate[int]{
		{Label: "keep", Value: 1}, {Label: "discard", Value: 2},
	})
	// The caller freezes the state, explicitly permits two callback calls, and
	// owns any callback costs. This example uses only recorded local answers.
	snapshot := "caller-owned frozen observation"
	calls := 0
	records, err := surface.PairedChoice("example", snapshot, menu, "keep",
		func(state string, labels []string) (*surface.ChoiceAnswer, error) {
			calls++
			return &surface.ChoiceAnswer{
				Choice: labels[0], Confidence: 800_000,
				Probabilities: map[string]surface.Millionths{labels[0]: 700_000, labels[1]: 300_000},
			}, nil
		})
	if err != nil {
		panic(err)
	}
	// Publish only after the entire pair succeeds. Persistence and dataset
	// uniqueness/budgets belong to the caller, not the collector.
	for _, record := range records {
		_ = json.NewEncoder(os.Stdout).Encode(record)
	}
	fmt.Println("callback calls:", calls)
	// Output:
	// {"case_id":"example","order":"original","candidates":["keep","discard"],"expected":"keep","choice":"keep"}
	// {"case_id":"example","order":"reversed","candidates":["discard","keep"],"expected":"keep","choice":"discard"}
	// callback calls: 2
}

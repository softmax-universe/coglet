package surface_test

import (
	"fmt"
	"reflect"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

func ExampleCompactingPrompt() {
	// Normal planning builds the structured system independently from the prose
	// eligible for compaction. Only local synthetic inputs are used here.
	prompt := surface.PlanningPrompt{Identity: "planner", Instructions: "choose a step",
		Kit: []string{"read"}, Goals: surface.PlanningString("first")}
	system, tail := prompt.Build()
	normal := prompt.GatewayInput()
	fmt.Println("normal:", normal["system"] == system, normal["user"] == tail)
	controller, err := surface.NewPrefixCompaction("old notes\nKEEP\n", len("old notes\n"), 0, 100, 9000)
	if err != nil {
		panic(err)
	}
	assembler, err := surface.NewCompactingPrompt(controller, system, surface.MaxCompactingPromptInputBytes)
	if err != nil {
		panic(err)
	}
	// The caller produces the summary externally. No provider is called.
	err = assembler.Stage(1, surface.PrefixSummary{Binding: assembler.Binding(), Text: "digest\n"})
	if err != nil {
		panic(err)
	}
	fmt.Println("staged:", assembler.Binding().Generation == 0)
	warm, err := assembler.Assemble(2, surface.PrefixOccupancy{Used: 89, Capacity: 100}, tail)
	if err != nil {
		panic(err)
	}
	prompt.Goals = surface.PlanningString("second")
	_, nextTail := prompt.Build()
	next, err := assembler.Assemble(99, surface.PrefixOccupancy{Used: 89, Capacity: 100}, nextTail)
	if err != nil {
		panic(err)
	}
	fmt.Println("warm:", warm.GatewayInput()["system"] == next.GatewayInput()["system"], warm.GatewayInput()["user"] != next.GatewayInput()["user"])
	restored, err := surface.RestoreCompactingPrompt(assembler.Snapshot())
	if err != nil {
		panic(err)
	}
	cold, err := assembler.Assemble(100, surface.PrefixOccupancy{Used: 89, Capacity: 100}, nextTail)
	if err != nil {
		panic(err)
	}
	replayed, err := restored.Assemble(100, surface.PrefixOccupancy{Used: 89, Capacity: 100}, nextTail)
	if err != nil {
		panic(err)
	}
	fmt.Println("cold:", cold.Decision == surface.PrefixCompactionActivated, cold.GatewayInput()["system"] == "digest\nKEEP\n"+system)
	fmt.Println("restore:", reflect.DeepEqual(cold.GatewayInput(), replayed.GatewayInput()))
	missing, err := assembler.Assemble(101, surface.PrefixOccupancy{Used: 89, Capacity: 100}, nextTail)
	if err != nil {
		panic(err)
	}
	fmt.Println("needs summary:", missing.GatewayInput() == nil)
	// Output:
	// normal: true true
	// staged: true
	// warm: true true
	// cold: true true
	// restore: true
	// needs summary: true
}

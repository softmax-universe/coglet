package surface_test

import (
	"fmt"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

func ExampleRetentionDecay() {
	// Logical memory-days come from caller-owned recorded events, never a clock.
	records, err := surface.InitializeRetention([]surface.RetentionSeed{
		{ID: "old-chatter", Kind: surface.RetentionEpisode, Weight: 1},
		{ID: "route", Kind: surface.RetentionFact, Weight: 1},
		{ID: "promise", Kind: surface.RetentionEpisode, Weight: 1, Pinned: true},
	}, 0)
	if err != nil {
		panic(err)
	}
	// Only explicit use reinforces state; looking up or sweeping never does.
	records, err = surface.UseRetention(records, []string{"route"}, 50)
	if err != nil {
		panic(err)
	}
	faded, err := surface.SweepRetention(records, 100, surface.MaxRetentionRecords)
	if err != nil {
		panic(err)
	}
	fmt.Println("faded:", faded)

	// Content was already authorized by the caller. The helper neither deletes
	// records nor injects anything: the caller explicitly builds a simulated plan.
	content := map[string]string{"old-chatter": "Yesterday's chatter", "route": "Use the north path", "promise": "Keep the owner's promise"}
	excluded := map[string]bool{}
	for _, id := range faded {
		excluded[id] = true
	}
	planningContext := []string{}
	for _, r := range records {
		if !excluded[r.ID] {
			planningContext = append(planningContext, content[r.ID])
		}
	}
	fmt.Println("planning context:", planningContext)
	fmt.Println("records still owned:", len(records))
	// Output:
	// faded: [old-chatter]
	// planning context: [Use the north path Keep the owner's promise]
	// records still owned: 3
}

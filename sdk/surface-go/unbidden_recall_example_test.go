package surface

import "fmt"

func ExampleUnbiddenRecall() {
	// In a real caller these snapshots have already passed its authorization
	// filter. The selector neither fetches records nor decides who may read them.
	records := []RecallRecord{{ID: "promise", Text: "check the red door", WeightPermille: 1000, Pinned: true}}
	perception := RecallQuery{Text: "red door", Limit: 1, Seed: 42, ForgetfulnessPermille: 1000}
	run := func() []string {
		state := UnbiddenRecallState{}
		var planningContext []string
		for _, now := range []uint64{10, 109, 110} {
			preview, err := UnbiddenRecall(records, perception, now, 100, state)
			if err != nil {
				panic(err)
			}
			if preview == nil {
				continue
			}
			// Explicit acceptance into caller-owned bounded planning, at most one
			// record for this event. Reject by discarding preview (no commit).
			if len(planningContext) >= 2 {
				continue
			}
			planningContext = append(planningContext, preview.Record().Text)
			if err := preview.Commit(&state); err != nil {
				panic(err)
			}
		}
		return planningContext
	}
	first, replay := run(), run() // offline, no provider, clock or store
	fmt.Println(first)
	fmt.Println(replay)
	// Output:
	// [check the red door check the red door]
	// [check the red door check the red door]
}

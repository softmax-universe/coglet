package surface_test

import (
	"fmt"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

// All metadata, payloads and names here are already authorized by the caller.
// Run: go test -run '^ExampleProjectMemoryView$' -v
func ExampleProjectMemoryView() {
	metadata := []surface.MemoryViewRecord{
		{ID: "m1", WriterID: "ann", WitnessIDs: []string{"ann", "bob"}},
		{ID: "m2", WriterID: "cy", WitnessIDs: []string{"cy"}},
	}
	payloads := []surface.RecallRecord{
		{ID: "m1", Text: "{ann} gave {bob} the lantern and said \"{ann} is kind\"", WeightPermille: 1000, Pinned: true},
		{ID: "m2", Text: "lantern oil is stored in the cellar", WeightPermille: 1000, Pinned: true},
	}
	crew := []surface.MemoryViewGroup{{ID: "crew", Sharing: surface.MemoryViewShared, MemberIDs: []string{"ann", "bob", "cy"}}}
	render := func(reader string, groups []surface.MemoryViewGroup) {
		ids, err := surface.ProjectMemoryView(metadata, reader, groups)
		if err != nil {
			panic(err)
		}
		fmt.Printf("%s view: %v\n", reader, ids)
		visible := make(map[string]bool, len(ids)) // Go string keys preserve raw UTF-8 identity.
		for _, id := range ids {
			visible[id] = true
		}
		var selected []surface.RecallRecord
		for _, record := range payloads {
			if visible[record.ID] {
				selected = append(selected, record)
			}
		}
		hits, err := surface.SelectRecall(selected, surface.RecallQuery{Text: "lantern", Seed: 1, Limit: 8}, 0)
		if err != nil {
			panic(err)
		}
		for _, hit := range hits {
			text, err := surface.RenderReaderPerspective(hit.Text, reader, []surface.ReaderPerspectiveName{{ID: "ann", DisplayName: "Annie"}})
			if err != nil {
				panic(err)
			}
			fmt.Println(text)
		}
	}
	render("ann", crew)
	render("bob", crew)
	afterDeparture := []surface.MemoryViewGroup{{ID: "crew", Sharing: surface.MemoryViewShared, MemberIDs: []string{"ann", "bob"}}}
	render("cy", afterDeparture)
	render("ann", afterDeparture)
	fmt.Printf("unchanged witnesses: %v / %v\n", metadata[0].WitnessIDs, metadata[1].WitnessIDs)
	// Output:
	// ann view: [m1 m2]
	// You gave bob the lantern and said "{ann} is kind"
	// lantern oil is stored in the cellar
	// bob view: [m1 m2]
	// Annie gave you the lantern and said "{ann} is kind"
	// lantern oil is stored in the cellar
	// cy view: [m2]
	// lantern oil is stored in the cellar
	// ann view: [m1]
	// You gave bob the lantern and said "{ann} is kind"
	// unchanged witnesses: [ann bob] / [cy]
}

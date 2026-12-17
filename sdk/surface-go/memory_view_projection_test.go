package surface

import (
	"fmt"
	"reflect"
	"sort"
	"strings"
	"testing"
)

func memoryViewFixture() []MemoryViewRecord {
	return []MemoryViewRecord{
		{ID: "m1", WriterID: "ann", WitnessIDs: []string{"ann", "bob"}},
		{ID: "m2", WriterID: "cy", WitnessIDs: []string{"cy"}},
	}
}

func memoryViewCrew(members ...string) []MemoryViewGroup {
	return []MemoryViewGroup{{ID: "crew", Sharing: MemoryViewShared, MemberIDs: members}}
}

func requireMemoryView(t *testing.T, records []MemoryViewRecord, reader string, groups []MemoryViewGroup, want ...string) {
	t.Helper()
	got, err := ProjectMemoryView(records, reader, groups)
	if err != nil || len(got) != len(want) || (len(got) > 0 && !reflect.DeepEqual(got, want)) {
		t.Fatalf("project(%q) = %q, %v; want %q", reader, got, err, want)
	}
}

func TestMemoryViewProjectionSharedDepartureAcceptance(t *testing.T) {
	records := memoryViewFixture()
	original := memoryViewFixture()
	before := memoryViewCrew("ann", "bob", "cy")
	for _, reader := range []string{"ann", "bob", "cy"} {
		requireMemoryView(t, records, reader, before, "m1", "m2")
	}
	after := memoryViewCrew("ann", "bob")
	requireMemoryView(t, records, "cy", after, "m2")
	requireMemoryView(t, records, "ann", after, "m1")
	requireMemoryView(t, records, "bob", after, "m1")
	// Rejoining is a fresh projection, not a witness transfer or retained cache.
	requireMemoryView(t, records, "cy", before, "m1", "m2")
	if !reflect.DeepEqual(records, original) || !reflect.DeepEqual(before, memoryViewCrew("ann", "bob", "cy")) || !reflect.DeepEqual(after, memoryViewCrew("ann", "bob")) {
		t.Fatal("caller metadata changed")
	}
}

func TestMemoryViewProjectionPerCharacterAndWriter(t *testing.T) {
	records := []MemoryViewRecord{{ID: "writer", WriterID: "ann"}, {ID: "witness", WriterID: "cy", WitnessIDs: []string{"bob"}}}
	groups := []MemoryViewGroup{{ID: "crew", Sharing: MemoryViewPerCharacter, MemberIDs: []string{"ann", "bob", "cy"}}}
	requireMemoryView(t, records, "ann", groups, "writer")
	requireMemoryView(t, records, "bob", groups, "witness")
	requireMemoryView(t, records, "cy", groups, "witness")
	requireMemoryView(t, records, "outsider", groups)
	groups[0].Sharing = MemoryViewShared
	requireMemoryView(t, records, "bob", groups, "witness", "writer")
}

func TestMemoryViewProjectionMultipleGroupsNoTransfer(t *testing.T) {
	records := []MemoryViewRecord{{ID: "ann-only", WriterID: "ann"}, {ID: "dee-only", WriterID: "dee"}}
	groups := []MemoryViewGroup{
		{ID: "ab", Sharing: MemoryViewShared, MemberIDs: []string{"ann", "bob"}},
		{ID: "bc", Sharing: MemoryViewShared, MemberIDs: []string{"bob", "cy"}},
		{ID: "bd", Sharing: MemoryViewShared, MemberIDs: []string{"bob", "dee"}},
	}
	requireMemoryView(t, records, "bob", groups, "ann-only", "dee-only")
	requireMemoryView(t, records, "cy", groups) // Bob's view is not a witness set.
	requireMemoryView(t, records, "ann", groups, "ann-only")
	got, err := ProjectMemoryView(records, "bob", groups)
	if err != nil {
		t.Fatal(err)
	}
	got[0] = "changed"
	requireMemoryView(t, records, "bob", groups, "ann-only", "dee-only")
}

func TestMemoryViewProjectionRawUnicodeIdentityAndOrder(t *testing.T) {
	ids := []string{"é", "e\u0301", "😀", "a", "A", " a ", "\u200d"}
	records := make([]MemoryViewRecord, len(ids))
	for i, id := range ids {
		records[i] = MemoryViewRecord{ID: id, WriterID: "é"}
	}
	want := append([]string(nil), ids...)
	sort.Strings(want)
	requireMemoryView(t, records, "é", nil, want...)
	requireMemoryView(t, records, "e\u0301", nil)
	groups := []MemoryViewGroup{
		{ID: "é", Sharing: MemoryViewShared, MemberIDs: []string{"é", "e\u0301", "A", "a"}},
		{ID: "e\u0301", Sharing: MemoryViewPerCharacter, MemberIDs: []string{"a"}},
	}
	requireMemoryView(t, records, "e\u0301", groups, want...)
	for i, j := 0, len(records)-1; i < j; i, j = i+1, j-1 {
		records[i], records[j] = records[j], records[i]
	}
	requireMemoryView(t, records, "é", nil, want...)
	// Canonically equivalent witnesses are distinct, not duplicates.
	requireMemoryView(t, []MemoryViewRecord{{ID: "r", WriterID: "a", WitnessIDs: []string{"é", "e\u0301"}}}, "é", nil, "r")
}

func TestMemoryViewProjectionMalformedExcludedInput(t *testing.T) {
	refuse := func(records []MemoryViewRecord, reader string, groups []MemoryViewGroup) {
		t.Helper()
		got, err := ProjectMemoryView(records, reader, groups)
		if err == nil || got != nil {
			t.Fatalf("wanted nil refusal, got %q, %v", got, err)
		}
	}
	for _, invalid := range []string{"", "\x00", "x\n", "\x7f", "\u0085", "\xff", strings.Repeat("é", 64) + "a"} {
		t.Run(fmt.Sprintf("ID_%x", invalid), func(t *testing.T) {
			refuse(nil, invalid, nil)
			refuse([]MemoryViewRecord{{ID: invalid, WriterID: "outsider"}}, "ann", nil)
			refuse([]MemoryViewRecord{{ID: "r", WriterID: invalid}}, "ann", nil)
			refuse([]MemoryViewRecord{{ID: "r", WriterID: "outsider", WitnessIDs: []string{invalid}}}, "ann", nil)
			refuse(nil, "ann", []MemoryViewGroup{{ID: invalid, Sharing: MemoryViewPerCharacter}})
			refuse(nil, "ann", []MemoryViewGroup{{ID: "g", Sharing: MemoryViewPerCharacter, MemberIDs: []string{invalid}}})
		})
	}
	r := MemoryViewRecord{ID: "r", WriterID: "outsider"}
	refuse([]MemoryViewRecord{r, r}, "ann", nil)
	refuse([]MemoryViewRecord{{ID: "r", WriterID: "outsider", WitnessIDs: []string{"bob", "bob"}}}, "ann", nil)
	g := MemoryViewGroup{ID: "g", Sharing: MemoryViewPerCharacter}
	refuse(nil, "ann", []MemoryViewGroup{g, g})
	refuse(nil, "ann", []MemoryViewGroup{{ID: "g", Sharing: MemoryViewPerCharacter, MemberIDs: []string{"bob", "bob"}}})
	for _, policy := range []MemoryViewSharing{"", "Shared", "unknown"} {
		refuse(nil, "ann", []MemoryViewGroup{{ID: "g", Sharing: policy}})
	}
	// A valid visible prefix must not escape when a later excluded record fails.
	refuse([]MemoryViewRecord{{ID: "visible", WriterID: "ann"}, {ID: "excluded", WriterID: "\xff"}}, "ann", nil)
	requireMemoryView(t, memoryViewFixture(), "ann", nil, "m1")
}

func TestMemoryViewProjectionInclusiveBounds(t *testing.T) {
	refuse := func(records []MemoryViewRecord, groups []MemoryViewGroup) {
		t.Helper()
		if got, err := ProjectMemoryView(records, "reader", groups); err == nil || got != nil {
			t.Fatalf("wanted nil refusal, got %q, %v", got, err)
		}
	}
	ids := make([]string, MaxMemoryViewWitnesses)
	for i := range ids {
		ids[i] = fmt.Sprintf("w%d", i)
	}
	r := MemoryViewRecord{ID: "r", WriterID: ids[0], WitnessIDs: ids}
	requireMemoryView(t, []MemoryViewRecord{r}, ids[63], nil, "r")
	refuse([]MemoryViewRecord{{ID: "r", WriterID: "extra", WitnessIDs: ids}}, nil)
	refuse([]MemoryViewRecord{{ID: "r", WriterID: ids[0], WitnessIDs: append(append([]string(nil), ids...), "extra")}}, nil)
	requireMemoryView(t, []MemoryViewRecord{{ID: "r", WriterID: "extra", WitnessIDs: ids[:63]}}, "extra", nil, "r")
	groups := make([]MemoryViewGroup, MaxMemoryViewGroups)
	for i := range groups {
		groups[i] = MemoryViewGroup{ID: fmt.Sprintf("g%d", i), Sharing: MemoryViewPerCharacter, MemberIDs: ids}
	}
	requireMemoryView(t, nil, "reader", groups)
	refuse(nil, append(append([]MemoryViewGroup(nil), groups...), MemoryViewGroup{ID: "extra", Sharing: MemoryViewShared}))
	refuse(nil, []MemoryViewGroup{{ID: "g", Sharing: MemoryViewPerCharacter, MemberIDs: append(append([]string(nil), ids...), "extra")}})
	groups[0].Sharing = MemoryViewShared
	requireMemoryView(t, []MemoryViewRecord{r}, ids[63], groups, "r")
	long := strings.Repeat("é", 64)
	requireMemoryView(t, []MemoryViewRecord{{ID: long, WriterID: long, WitnessIDs: []string{long}}}, long, []MemoryViewGroup{{ID: long, Sharing: MemoryViewShared, MemberIDs: []string{long}}}, long)
	records := make([]MemoryViewRecord, MaxMemoryViewRecords)
	for i := range records {
		records[i] = MemoryViewRecord{ID: fmt.Sprintf("r%04d", i), WriterID: "reader"}
	}
	got, err := ProjectMemoryView(records, "reader", nil)
	if err != nil || len(got) != MaxMemoryViewRecords {
		t.Fatalf("record bound: %d, %v", len(got), err)
	}
	refuse(append(records, MemoryViewRecord{ID: "extra", WriterID: "outsider"}), nil)
}

func TestMemoryViewProjectionOfflineRecallRenderingAcceptance(t *testing.T) {
	payloads := []RecallRecord{
		{ID: "m1", Text: "{ann} gave {bob} the lantern and said \"{ann} is kind\"", WeightPermille: 1000, Pinned: true},
		{ID: "m2", Text: "lantern oil is stored in the cellar", WeightPermille: 1000, Pinned: true},
	}
	replay := func(reader string, groups []MemoryViewGroup) []string {
		t.Helper()
		ids, err := ProjectMemoryView(memoryViewFixture(), reader, groups)
		if err != nil {
			t.Fatal(err)
		}
		visible := make(map[string]bool, len(ids))
		for _, id := range ids {
			visible[id] = true
		}
		var authorized []RecallRecord
		for _, r := range payloads {
			if visible[r.ID] {
				authorized = append(authorized, r)
			}
		}
		hits, err := SelectRecall(authorized, RecallQuery{Text: "lantern", Seed: 1, Limit: 8}, 0)
		if err != nil {
			t.Fatal(err)
		}
		out := make([]string, 0, len(hits))
		for _, hit := range hits {
			text, err := RenderReaderPerspective(hit.Text, reader, []ReaderPerspectiveName{{ID: "ann", DisplayName: "Annie"}})
			if err != nil {
				t.Fatal(err)
			}
			out = append(out, text)
		}
		return out
	}
	before, after := memoryViewCrew("ann", "bob", "cy"), memoryViewCrew("ann", "bob")
	if got := replay("ann", before); len(got) != 2 || got[0] != "You gave bob the lantern and said \"{ann} is kind\"" {
		t.Fatal(got)
	}
	if got := replay("bob", before); len(got) != 2 || got[0] != "Annie gave you the lantern and said \"{ann} is kind\"" {
		t.Fatal(got)
	}
	if !reflect.DeepEqual(replay("bob", before), replay("bob", before)) {
		t.Fatal("offline replay diverged")
	}
	if got := replay("cy", after); !reflect.DeepEqual(got, []string{"lantern oil is stored in the cellar"}) {
		t.Fatal(got)
	}
	if got := replay("ann", after); len(got) != 1 {
		t.Fatal(got)
	}
}

package surface

import (
	"fmt"
	"reflect"
	"strings"
	"testing"
)

func seenState(s string) *string { return &s }
func lookSeen(t *testing.T, table *LastSeenTable, reader, thing string, state *string, at uint64) *LastSeenDiff {
	t.Helper()
	diff, err := table.Look(reader, thing, state, at)
	if err != nil {
		t.Fatal(err)
	}
	return diff
}

func TestLastSeen(t *testing.T) {
	t.Run("last_seen_diff_is_told_once", func(t *testing.T) {
		var table LastSeenTable
		if lookSeen(t, &table, "ann", "Chest", nil, 0) != nil {
			t.Fatal("unknown absent")
		}
		for _, at := range []uint64{0, 10} {
			if lookSeen(t, &table, "ann", "Chest", seenState("full"), at) != nil {
				t.Fatal("baseline/unchanged emitted")
			}
		}
		d := lookSeen(t, &table, "ann", "Chest", seenState("empty"), 20)
		if d == nil || d.Render() != "Chest was full when you last saw it. Now it is empty." {
			t.Fatalf("change: %+v", d)
		}
		// Returned values and the input pointer do not alias retained state.
		*d.Now = "tampered"
		if lookSeen(t, &table, "ann", "Chest", seenState("empty"), 30) != nil {
			t.Fatal("repeat emitted")
		}
		d = lookSeen(t, &table, "ann", "Chest", nil, 40)
		if d == nil || d.Now != nil || d.Render() != "Chest was empty when you last saw it. Now it is gone." {
			t.Fatalf("gone: %+v", d)
		}
		if table.Len() != 0 || lookSeen(t, &table, "ann", "Chest", nil, 50) != nil {
			t.Fatal("disappearance not removed")
		}
		state := "restocked"
		if lookSeen(t, &table, "ann", "Chest", &state, 60) != nil {
			t.Fatal("reappearance must be baseline")
		}
		state = "mutated"
		if lookSeen(t, &table, "ann", "Chest", seenState("restocked"), 60) != nil {
			t.Fatal("input aliases row")
		}
		d = lookSeen(t, &table, "ann", "Chest", seenState(""), 60)
		if d == nil || d.Now == nil || *d.Now != "" {
			t.Fatal("empty state is present")
		}
	})
	t.Run("readers_are_isolated", func(t *testing.T) {
		var table LastSeenTable
		lookSeen(t, &table, "ann", "box", seenState("full"), 0)
		lookSeen(t, &table, "bob", "box", seenState("closed"), 0)
		if d := lookSeen(t, &table, "ann", "box", seenState("empty"), 1); d == nil || d.Was != "full" {
			t.Fatal(d)
		}
		if lookSeen(t, &table, "bob", "box", seenState("closed"), 1) != nil {
			t.Fatal("reader leakage")
		}
		lookSeen(t, &table, "ann", "box", nil, 2)
		if table.Len() != 1 {
			t.Fatal("wrong removal")
		}
		if d := lookSeen(t, &table, "bob", "box", nil, 2); d == nil || d.Was != "closed" {
			t.Fatal(d)
		}
	})
	t.Run("refused_inputs_do_not_mutate_state", func(t *testing.T) {
		var table LastSeenTable
		lookSeen(t, &table, "ann", "box", seenState("full"), 10)
		snapshot := func() LastSeenTable {
			copy := LastSeenTable{nowMS: table.nowMS, rows: make(map[lastSeenKey]lastSeenRow)}
			for k, v := range table.rows {
				copy.rows[k] = v
			}
			return copy
		}
		invalid := []string{"", strings.Repeat("x", 129), "a\n", "\u0085", string([]byte{0xff})}
		for _, id := range invalid {
			for _, reader := range []bool{false, true} {
				before := snapshot()
				r, thing := "ann", id
				if reader {
					r, thing = id, "box"
				}
				if d, err := table.Look(r, thing, seenState("empty"), 99); err == nil || d != nil {
					t.Fatal("invalid ID accepted")
				}
				if !reflect.DeepEqual(table, before) {
					t.Fatal("ID refusal mutated table")
				}
			}
		}
		for _, state := range []string{strings.Repeat("x", 2049), strings.Repeat("é", 1025), string([]byte{0xff})} {
			before := snapshot()
			if d, err := table.Look("ann", "box", &state, 99); err == nil || d != nil {
				t.Fatal("invalid state accepted")
			}
			if !reflect.DeepEqual(table, before) {
				t.Fatal("state refusal mutated table")
			}
		}
		for _, state := range []*string{nil, seenState("new")} {
			before := snapshot()
			if _, err := table.Look("ann", "box", state, 9); err == nil {
				t.Fatal("regressed time accepted")
			}
			if !reflect.DeepEqual(table, before) {
				t.Fatal("clock refusal mutated table")
			}
		}
		// Exact byte limits are accepted, including multibyte UTF-8 IDs and states.
		lookSeen(t, &table, strings.Repeat("é", 64), strings.Repeat("x", 128), seenState(strings.Repeat("é", 1024)), 10)
		for table.Len() < MaxLastSeenRows {
			lookSeen(t, &table, "ann", fmt.Sprintf("box%d", table.Len()), seenState("full"), 10)
		}
		before := snapshot()
		if d, err := table.Look("bob", "extra", seenState("full"), 99); err == nil || d != nil {
			t.Fatal("capacity accepted")
		}
		if !reflect.DeepEqual(table, before) {
			t.Fatal("capacity refusal mutated table")
		}
		// Updates and absent no-ops work at capacity; a no-op advances the clock too.
		lookSeen(t, &table, "ann", "box", seenState("empty"), 10)
		lookSeen(t, &table, "bob", "unknown", nil, 11)
		if table.LogicalTime() != 11 {
			t.Fatal("no-op did not advance")
		}
		if _, err := table.Look("bob", "unknown", nil, 10); err == nil {
			t.Fatal("global clock not enforced")
		}
		lookSeen(t, &table, "ann", "box", nil, 11)
		lookSeen(t, &table, "bob", "extra", seenState("full"), 11)
		if table.Len() != MaxLastSeenRows {
			t.Fatal("removal did not free capacity")
		}
	})
	t.Run("replay_is_identical", func(t *testing.T) {
		replay := func() (LastSeenTable, []string) {
			var table LastSeenTable
			var output []string
			for _, op := range []struct {
				reader, thing string
				state         *string
				at            uint64
			}{
				{"a", "box", seenState("full"), 0}, {"b", "box", seenState("empty"), 1},
				{"a", "box", seenState("empty"), 2}, {"a", "box", nil, 3},
				{"a", "box", nil, 4}, {"a", "box", seenState("full"), 5},
				{"b", "box", seenState("full"), 5}, {"a", "box", seenState("bad"), 4},
			} {
				d, err := table.Look(op.reader, op.thing, op.state, op.at)
				if err != nil {
					output = append(output, err.Error())
				} else if d != nil {
					output = append(output, d.Render())
				}
			}
			return table, output
		}
		a, oa := replay()
		b, ob := replay()
		if len(oa) != 4 || !reflect.DeepEqual(a, b) || !reflect.DeepEqual(oa, ob) {
			t.Fatalf("replay mismatch: %v / %v", oa, ob)
		}
	})
}

func ExampleLastSeenTable() {
	var table LastSeenTable
	full, empty := "full", "empty"
	// Inputs and times come from the caller's recorded observations, not a clock
	// or an adapter call made by this utility. Errors must be handled by callers.
	if _, err := table.Look("ann", "Chest", &full, 0); err != nil {
		panic(err)
	}
	diff, err := table.Look("ann", "Chest", &empty, 10)
	if err != nil {
		panic(err)
	}
	if diff != nil {
		fmt.Println(diff.Render())
	}
	diff, err = table.Look("ann", "Chest", &empty, 20)
	if err != nil {
		panic(err)
	}
	fmt.Println(diff == nil)
	// Output:
	// Chest was full when you last saw it. Now it is empty.
	// true
}

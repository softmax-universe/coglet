package surface

import (
	"fmt"
	"reflect"
	"strings"
	"testing"
)

func ExampleLastSeenTable_ObserveBatch() {
	var table LastSeenTable
	full, empty := "full", "empty"
	limits := DefaultLastSeenOutputLimits()
	if _, err := table.ObserveBatch([]LastSeenObservation{
		{Reader: "ann", Thing: "Chest", State: &full, NowMS: 0},
		{Reader: "bob", Thing: "Chest", State: &full, NowMS: 0},
	}, limits); err != nil {
		panic(err)
	}
	diffs, err := table.ObserveBatch([]LastSeenObservation{
		{Reader: "bob", Thing: "Chest", State: &empty, NowMS: 10},
		{Reader: "ann", Thing: "Chest", State: nil, NowMS: 10},
	}, limits)
	if err != nil {
		panic(err)
	}
	for _, d := range diffs {
		fmt.Println(d.Reader + ": " + d.Diff.Render())
	}
	// Output:
	// bob: Chest was full when you last saw it. Now it is empty.
	// ann: Chest was full when you last saw it. Now it is gone.
}

func cloneLastSeen(t LastSeenTable) LastSeenTable {
	c := LastSeenTable{nowMS: t.nowMS}
	if t.rows != nil {
		c.rows = make(map[lastSeenKey]lastSeenRow, len(t.rows))
		for k, v := range t.rows {
			c.rows[k] = v
		}
	}
	return c
}

func batchSeen(t *testing.T, table *LastSeenTable, obs []LastSeenObservation, limits LastSeenOutputLimits) []LastSeenReaderDiff {
	t.Helper()
	out, err := table.ObserveBatch(obs, limits)
	if err != nil {
		t.Fatal(err)
	}
	return out
}

func refuseLastSeenBatch(t *testing.T, table *LastSeenTable, obs []LastSeenObservation, limits LastSeenOutputLimits) {
	t.Helper()
	before := cloneLastSeen(*table)
	if out, err := table.ObserveBatch(obs, limits); err == nil || out != nil {
		t.Fatalf("expected nil output and refusal: %v %v", out, err)
	}
	if !reflect.DeepEqual(*table, before) {
		t.Fatal("refusal changed rows or clock")
	}
}

func TestLastSeenBatchMatchesSequentialLook(t *testing.T) {
	var batch, seq LastSeenTable
	for _, table := range []*LastSeenTable{&batch, &seq} {
		lookSeen(t, table, "ann", "box", seenState("full"), 10)
		lookSeen(t, table, "bob", "box", seenState("closed"), 10)
		lookSeen(t, table, "ann", "omitted", seenState("kept"), 10)
	}
	observations := []LastSeenObservation{
		{"ann", "new", seenState("baseline"), 10},
		{"bob", "box", seenState("open"), 11},
		{"ann", "unknown", nil, 11},
		{"ann", "box", nil, 12},
		{"bob", "silent", seenState(""), 12},
	}
	var want []LastSeenReaderDiff
	for _, o := range observations {
		d := lookSeen(t, &seq, o.Reader, o.Thing, o.State, o.NowMS)
		if d != nil {
			want = append(want, LastSeenReaderDiff{o.Reader, *d})
		}
	}
	got := batchSeen(t, &batch, observations, DefaultLastSeenOutputLimits())
	if !reflect.DeepEqual(got, want) || !reflect.DeepEqual(batch, seq) {
		t.Fatalf("batch differs from Look: %v / %v", got, want)
	}
	if len(got) != 2 || got[0].Reader != "bob" || got[1].Reader != "ann" {
		t.Fatal("output order/labels")
	}
	*got[0].Diff.Now = "tampered"
	observations[0].State = seenState("changed input")
	if lookSeen(t, &batch, "bob", "box", seenState("open"), 12) != nil {
		t.Fatal("output aliases row")
	}
	if lookSeen(t, &batch, "ann", "omitted", seenState("kept"), 12) != nil {
		t.Fatal("omission disappeared")
	}
	if lookSeen(t, &batch, "ann", "new", seenState("baseline"), 12) != nil {
		t.Fatal("input aliases row")
	}
}

func TestLastSeenBatchLateFailurePreservesRowsAndClock(t *testing.T) {
	var table LastSeenTable
	lookSeen(t, &table, "ann", "box", seenState("full"), 10)
	bad := []LastSeenObservation{
		{"", "bad", nil, 20}, {"ann", "bad\n", nil, 20},
		{strings.Repeat("x", 129), "bad", nil, 20},
		{"ann", "bad", seenState(string([]byte{0xff})), 20},
		{"ann", "bad", seenState(strings.Repeat("é", 1025)), 20},
		{"ann", "bad", nil, 9}, {"ann", "bad", nil, 14},
	}
	for _, o := range bad {
		refuseLastSeenBatch(t, &table, []LastSeenObservation{{"ann", "box", seenState("empty"), 15}, o}, DefaultLastSeenOutputLimits())
	}
	// A later observation at the old time still succeeds: failed staging consumed no time.
	if d := lookSeen(t, &table, "ann", "box", seenState("empty"), 10); d == nil || d.Was != "full" {
		t.Fatal("failed batch consumed baseline")
	}
	var zero LastSeenTable
	refuseLastSeenBatch(t, &zero, []LastSeenObservation{{"ann", "new", seenState("x"), 1}, {"ann", "bad", nil, 0}}, DefaultLastSeenOutputLimits())
}

func TestLastSeenBatchOutputLimitRefusalIsAtomic(t *testing.T) {
	var table LastSeenTable
	lookSeen(t, &table, "é", "箱", seenState("旧"), 1)
	lookSeen(t, &table, "bob", "box", seenState("full"), 1)
	obs := []LastSeenObservation{{"é", "箱", seenState("新"), 2}, {"bob", "box", nil, 2}}
	bytes := len("é箱旧新") + len("bobboxfull")
	for _, limits := range []LastSeenOutputLimits{
		{0, bytes}, {1, bytes}, {2, bytes - 1}, {2, 0},
		{-1, bytes}, {2, -1}, {MaxLastSeenBatch + 1, bytes}, {2, MaxLastSeenOutputBytes + 1},
	} {
		refuseLastSeenBatch(t, &table, obs, limits)
	}
	out := batchSeen(t, &table, obs, LastSeenOutputLimits{2, bytes})
	if len(out) != 2 || out[1].Diff.Now != nil {
		t.Fatal(out)
	}
	// Zero limits still permit silent observations and advance logical time.
	batchSeen(t, &table, []LastSeenObservation{{"é", "箱", seenState("新"), 3}, {"bob", "unknown", nil, 3}}, LastSeenOutputLimits{})
	if table.LogicalTime() != 3 {
		t.Fatal("silent batch did not advance time")
	}
	// Invalid limits are refused even for an empty batch.
	refuseLastSeenBatch(t, &table, nil, LastSeenOutputLimits{-1, 0})
}

func TestLastSeenBatchDuplicatePairsAndReaderIsolation(t *testing.T) {
	var table LastSeenTable
	lookSeen(t, &table, "ann", "box", seenState("full"), 0)
	lookSeen(t, &table, "bob", "box", seenState("closed"), 0)
	refuseLastSeenBatch(t, &table, []LastSeenObservation{{"ann", "box", nil, 1}, {"ann", "box", seenState("new"), 2}}, DefaultLastSeenOutputLimits())
	refuseLastSeenBatch(t, &table, []LastSeenObservation{{"ann", "unknown", nil, 1}, {"ann", "unknown", nil, 1}}, DefaultLastSeenOutputLimits())
	out := batchSeen(t, &table, []LastSeenObservation{{"ann", "box", seenState("empty"), 1}, {"bob", "box", seenState("open"), 1}}, DefaultLastSeenOutputLimits())
	if len(out) != 2 || out[0].Reader != "ann" || out[0].Diff.Was != "full" || out[1].Reader != "bob" || out[1].Diff.Was != "closed" {
		t.Fatal(out)
	}
	if out := batchSeen(t, &table, []LastSeenObservation{{"ann", "box", seenState("empty"), 1}, {"bob", "box", seenState("open"), 1}}, DefaultLastSeenOutputLimits()); len(out) != 0 {
		t.Fatal("repeated change emitted")
	}
}

func TestLastSeenBatchDisappearanceCapacityAndEqualTime(t *testing.T) {
	var table LastSeenTable
	if out := batchSeen(t, &table, nil, LastSeenOutputLimits{}); len(out) != 0 || table.LogicalTime() != 0 || table.rows != nil {
		t.Fatal("empty batch mutated zero table")
	}
	for i := 0; i < MaxLastSeenRows; i++ {
		lookSeen(t, &table, "ann", fmt.Sprintf("box%d", i), seenState("full"), 10)
	}
	// Capacity checks follow input order, not a net row-count calculation.
	refuseLastSeenBatch(t, &table, []LastSeenObservation{{"bob", "new", seenState("full"), 11}, {"ann", "box0", nil, 11}}, DefaultLastSeenOutputLimits())
	// A late capacity failure also rolls back an earlier valid update.
	refuseLastSeenBatch(t, &table, []LastSeenObservation{{"ann", "box0", seenState("empty"), 11}, {"bob", "new", seenState("full"), 11}}, DefaultLastSeenOutputLimits())
	out := batchSeen(t, &table, []LastSeenObservation{{"ann", "box0", nil, 10}, {"bob", "new", seenState(""), 10}}, DefaultLastSeenOutputLimits())
	if len(out) != 1 || out[0].Diff.Now != nil || table.Len() != MaxLastSeenRows || table.LogicalTime() != 10 {
		t.Fatal("disappearance failed to free capacity")
	}
	batchSeen(t, &table, nil, DefaultLastSeenOutputLimits())
	if table.LogicalTime() != 10 {
		t.Fatal("empty advanced clock")
	}
	// The inclusive batch and byte maxima accept 256 maximum-sized diffs.
	var max LastSeenTable
	obs := make([]LastSeenObservation, MaxLastSeenBatch)
	for i := range obs {
		reader := fmt.Sprintf("%0128d", i)
		thing := strings.Repeat("é", 64)
		lookSeen(t, &max, reader, thing, seenState(strings.Repeat("a", MaxLastSeenStateBytes)), 0)
		obs[i] = LastSeenObservation{reader, thing, seenState(strings.Repeat("b", MaxLastSeenStateBytes)), ^uint64(0)}
	}
	if got := batchSeen(t, &max, obs, DefaultLastSeenOutputLimits()); len(got) != MaxLastSeenBatch {
		t.Fatal("inclusive maximum refused")
	}
	refuseLastSeenBatch(t, &max, append(obs, LastSeenObservation{"extra", "box", nil, ^uint64(0)}), DefaultLastSeenOutputLimits())
	batchSeen(t, &max, []LastSeenObservation{{"ann", "unknown", nil, ^uint64(0)}}, LastSeenOutputLimits{})
	if max.LogicalTime() != ^uint64(0) {
		t.Fatal("maximum equal time not preserved")
	}
}

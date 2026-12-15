package surface

import (
	"fmt"
	"math"
	"reflect"
	"strings"
	"testing"
)

func overheadRequest(id string, time int64) ToolOverheadRequest {
	return ToolOverheadRequest{RequestID: id, Time: time, CatalogComplete: true, InvocationsComplete: true,
		Tools: []ToolOverheadCatalogEntry{{"b:v1", 7}, {"a:v1", 12}}}
}
func overheadObservation(requests ...ToolOverheadRequest) ToolOverheadObservation {
	return ToolOverheadObservation{ScopeID: "session:1", TokenCountBasis: "tokenizer:v1", Requests: requests}
}

var overheadWindow = ToolOverheadWindow{10, 20}

func TestToolOverheadValidReferenceVectors(t *testing.T) {
	r1 := overheadRequest("r1", 10)
	r1.Invocations = []ToolOverheadInvocation{{"i1", "a:v1"}, {"i2", "a:v1"}}
	input := overheadObservation(overheadRequest("before", 9), r1, overheadRequest("r2", 19), overheadRequest("after", 20))
	got, err := AccountToolOverhead(input, overheadWindow)
	want := &ToolOverheadReport{ScopeID: "session:1", TokenCountBasis: "tokenizer:v1", Window: overheadWindow,
		ValidatedRequests: 4, SelectedRequests: 2, AccountingBasis: ToolOverheadAccountingBasis,
		Tools: []ToolOverheadRow{
			{"a:v1", 12, ToolOverheadCounts{2, 2, 1, 1, 24, 12}},
			{"b:v1", 7, ToolOverheadCounts{2, 0, 0, 2, 14, 14}},
		}, Totals: ToolOverheadCounts{4, 2, 1, 3, 38, 26}}
	if err != nil || !reflect.DeepEqual(got, want) {
		t.Fatalf("got %+v, %v; want %+v", got, err, want)
	}
	// Later use must not retroactively erase the earlier unused exposure.
	later := overheadRequest("later", 19)
	later.Invocations = []ToolOverheadInvocation{{"i3", "b:v1"}}
	got, err = AccountToolOverhead(overheadObservation(overheadRequest("early", 10), later), overheadWindow)
	if err != nil || got.Tools[1].UnusedExposures != 1 || got.Tools[1].UnusedSuppliedSchemaTokens != 7 {
		t.Fatalf("later use: %+v %v", got, err)
	}
	// Equal timestamps, zero-token schemas and empty catalogs are permitted.
	empty := overheadRequest("empty", 10)
	empty.Tools = nil
	zero := overheadRequest("zero", 10)
	zero.Tools = []ToolOverheadCatalogEntry{{"zero", 0}}
	got, err = AccountToolOverhead(overheadObservation(empty, zero), overheadWindow)
	if err != nil || got.SelectedRequests != 2 || got.Totals != (ToolOverheadCounts{1, 0, 0, 1, 0, 0}) {
		t.Fatalf("zero: %+v %v", got, err)
	}
}

func TestToolOverheadEmptyWindow(t *testing.T) {
	for _, request := range []ToolOverheadRequest{overheadRequest("before", 9), overheadRequest("end", 20)} {
		got, err := AccountToolOverhead(overheadObservation(request), overheadWindow)
		if err != nil || got.SelectedRequests != 0 || got.ValidatedRequests != 1 || len(got.Tools) != 0 || got.Totals != (ToolOverheadCounts{}) {
			t.Fatalf("empty window: %+v %v", got, err)
		}
	}
	empty := overheadRequest("empty", 10)
	empty.Tools = nil
	got, err := AccountToolOverhead(overheadObservation(empty), overheadWindow)
	if err != nil || got.SelectedRequests != 1 || len(got.Tools) != 0 || got.Totals != (ToolOverheadCounts{}) {
		t.Fatalf("empty catalog: %+v %v", got, err)
	}
}

func TestToolOverheadInvalidInputOutsideWindow(t *testing.T) {
	mutations := map[string]func(*ToolOverheadRequest){
		"duplicate request":                    func(r *ToolOverheadRequest) { r.RequestID = "r1" },
		"regressed time":                       func(r *ToolOverheadRequest) { r.Time = 8 },
		"negative time":                        func(r *ToolOverheadRequest) { r.Time = -1 },
		"oversized time":                       func(r *ToolOverheadRequest) { r.Time = ToolOverheadMaxTime + 1 },
		"catalog incomplete":                   func(r *ToolOverheadRequest) { r.CatalogComplete = false },
		"invocations incomplete":               func(r *ToolOverheadRequest) { r.InvocationsComplete = false },
		"changed schema":                       func(r *ToolOverheadRequest) { r.Tools[0].SchemaTokens++ },
		"duplicate tool":                       func(r *ToolOverheadRequest) { r.Tools = append(r.Tools, r.Tools[0]) },
		"negative tokens":                      func(r *ToolOverheadRequest) { r.Tools[0].SchemaTokens = -1 },
		"oversized tokens":                     func(r *ToolOverheadRequest) { r.Tools[0].SchemaTokens = ToolOverheadMaxSchemaTokens + 1 },
		"missing tool":                         func(r *ToolOverheadRequest) { r.Invocations = []ToolOverheadInvocation{{"other", "missing"}} },
		"duplicate invocation across requests": func(r *ToolOverheadRequest) { r.Invocations = []ToolOverheadInvocation{{"i1", "b:v1"}} },
		"duplicate invocation within request": func(r *ToolOverheadRequest) {
			r.Invocations = []ToolOverheadInvocation{{"other", "b:v1"}, {"other", "b:v1"}}
		},
		"too many tools": func(r *ToolOverheadRequest) {
			r.Tools = make([]ToolOverheadCatalogEntry, ToolOverheadMaxToolsPerRequest+1)
		},
		"too many invocations": func(r *ToolOverheadRequest) {
			r.Invocations = make([]ToolOverheadInvocation, ToolOverheadMaxInvocationsPerRequest+1)
		},
	}
	for _, invalid := range []string{"", strings.Repeat("x", 129), "with space", "é", "a\n", "a/"} {
		value := invalid
		mutations["request ID "+value] = func(r *ToolOverheadRequest) { r.RequestID = value }
		mutations["tool ID "+value] = func(r *ToolOverheadRequest) { r.Tools[0].ToolID = value }
		mutations["invocation ID "+value] = func(r *ToolOverheadRequest) { r.Invocations = []ToolOverheadInvocation{{value, "a:v1"}} }
		mutations["invocation tool ID "+value] = func(r *ToolOverheadRequest) { r.Invocations = []ToolOverheadInvocation{{"other", value}} }
	}
	for name, mutate := range mutations {
		t.Run(name, func(t *testing.T) {
			first := overheadRequest("r1", 10)
			first.Invocations = []ToolOverheadInvocation{{"i1", "a:v1"}}
			last := overheadRequest("last", 30)
			mutate(&last)
			input := overheadObservation(first, last)
			before := fmt.Sprintf("%#v", input)
			got, err := AccountToolOverhead(input, overheadWindow)
			if err == nil || got != nil {
				t.Fatalf("must atomically refuse: %+v %v", got, err)
			}
			if fmt.Sprintf("%#v", input) != before {
				t.Fatal("input mutated")
			}
		})
	}
}

func TestToolOverheadLimits(t *testing.T) {
	check := func(input ToolOverheadObservation, window ToolOverheadWindow, valid bool) {
		t.Helper()
		got, err := AccountToolOverhead(input, window)
		if valid && (err != nil || got == nil) || !valid && (err == nil || got != nil) {
			t.Fatalf("valid=%v, got=%+v err=%v", valid, got, err)
		}
	}
	check(overheadObservation(), overheadWindow, false)
	for _, window := range []ToolOverheadWindow{{10, 10}, {20, 10}, {-1, 20}, {0, ToolOverheadMaxTime + 1}} {
		check(overheadObservation(overheadRequest("r", 10)), window, false)
	}
	for _, bad := range []string{"", "with space", strings.Repeat("a", 129)} {
		input := overheadObservation(overheadRequest("r", 10))
		input.ScopeID = bad
		check(input, overheadWindow, false)
		input = overheadObservation(overheadRequest("r", 10))
		input.TokenCountBasis = bad
		check(input, overheadWindow, false)
	}
	boundary := overheadRequest(strings.Repeat("r", 128), ToolOverheadMaxTime-1)
	boundary.Tools = []ToolOverheadCatalogEntry{{strings.Repeat("a", 128), ToolOverheadMaxSchemaTokens}}
	check(overheadObservation(boundary), ToolOverheadWindow{0, ToolOverheadMaxTime}, true)
	boundary.Time = ToolOverheadMaxTime
	check(overheadObservation(boundary), ToolOverheadWindow{0, ToolOverheadMaxTime}, true)
	tools := overheadRequest("r", 30)
	tools.Tools = nil
	for i := 0; i < ToolOverheadMaxToolsPerRequest; i++ {
		tools.Tools = append(tools.Tools, ToolOverheadCatalogEntry{fmt.Sprintf("tool:%d", i), 1})
	}
	check(overheadObservation(tools), overheadWindow, true)
	tools.Tools = append(tools.Tools, ToolOverheadCatalogEntry{"over", 1})
	check(overheadObservation(tools), overheadWindow, false)
	calls := overheadRequest("r", 30)
	for i := 0; i < ToolOverheadMaxInvocationsPerRequest; i++ {
		calls.Invocations = append(calls.Invocations, ToolOverheadInvocation{fmt.Sprintf("i:%d", i), "a:v1"})
	}
	check(overheadObservation(calls), overheadWindow, true)
	calls.Invocations = append(calls.Invocations, ToolOverheadInvocation{"over", "a:v1"})
	check(overheadObservation(calls), overheadWindow, false)
	requests := make([]ToolOverheadRequest, ToolOverheadMaxRequests)
	for i := range requests {
		requests[i] = overheadRequest(fmt.Sprintf("r:%d", i), 30)
		requests[i].Tools = nil
	}
	check(overheadObservation(requests...), overheadWindow, true)
	check(overheadObservation(append(requests, overheadRequest("over", 30))...), overheadWindow, false)
	// Distinct identities are capped independently of request/catalog limits.
	var batches []ToolOverheadRequest
	for i := 0; i < ToolOverheadMaxDistinctTools; i += 100 {
		r := overheadRequest(fmt.Sprintf("r:%d", i), 30)
		r.Tools = nil
		for j := i; j < i+100; j++ {
			r.Tools = append(r.Tools, ToolOverheadCatalogEntry{fmt.Sprintf("t:%d", j), ToolOverheadMaxSchemaTokens})
		}
		batches = append(batches, r)
	}
	check(overheadObservation(batches...), overheadWindow, true)
	over := overheadRequest("over", 30)
	over.Tools = []ToolOverheadCatalogEntry{{"over", 1}}
	check(overheadObservation(append(batches, over)...), overheadWindow, false)
	// Largest token total permitted by request/catalog bounds is exact, not int32.
	max := make([]ToolOverheadRequest, ToolOverheadMaxRequests)
	for i := range max {
		max[i] = overheadRequest(fmt.Sprintf("r:%d", i), 10)
		max[i].Tools = nil
		for j := 0; j < ToolOverheadMaxToolsPerRequest; j++ {
			max[i].Tools = append(max[i].Tools, ToolOverheadCatalogEntry{fmt.Sprintf("t:%d", j), ToolOverheadMaxSchemaTokens})
		}
	}
	got, err := AccountToolOverhead(overheadObservation(max...), overheadWindow)
	want := int64(ToolOverheadMaxRequests*ToolOverheadMaxToolsPerRequest) * ToolOverheadMaxSchemaTokens
	if err != nil || got.Totals.SuppliedSchemaTokens != want || got.Totals.UnusedSuppliedSchemaTokens != want {
		t.Fatalf("max totals: %+v %v", got, err)
	}
}

func TestToolOverheadCheckedTotals(t *testing.T) {
	// API bounds preclude int64 overflow today; keep checked addition independently
	// exercised so future limit changes cannot silently turn it into wrapping math.
	for field := 0; field < 6; field++ {
		counts := ToolOverheadCounts{1, 2, 3, 4, 5, 6}
		delta := ToolOverheadCounts{}
		targets := []*int64{&counts.Exposures, &counts.Invocations, &counts.RequestsWithInvocation, &counts.UnusedExposures, &counts.SuppliedSchemaTokens, &counts.UnusedSuppliedSchemaTokens}
		deltas := []*int64{&delta.Exposures, &delta.Invocations, &delta.RequestsWithInvocation, &delta.UnusedExposures, &delta.SuppliedSchemaTokens, &delta.UnusedSuppliedSchemaTokens}
		*targets[field] = math.MaxInt64
		*deltas[field] = 1
		before := counts
		if addToolOverheadCounts(&counts, delta) || counts != before {
			t.Fatal("overflow not atomically refused")
		}
	}
}

func TestToolOverheadReplay(t *testing.T) {
	input := overheadObservation(overheadRequest("r1", 10), overheadRequest("r2", 19))
	input.Requests[1].Invocations = []ToolOverheadInvocation{{"i1", "a:v1"}, {"i2", "a:v1"}}
	before := fmt.Sprintf("%#v", input)
	first, err := AccountToolOverhead(input, overheadWindow)
	if err != nil {
		t.Fatal(err)
	}
	for i := 0; i < 50; i++ {
		replay, err := AccountToolOverhead(input, overheadWindow)
		if err != nil || !reflect.DeepEqual(first, replay) {
			t.Fatalf("nondeterministic replay: %+v %v", replay, err)
		}
	}
	if fmt.Sprintf("%#v", input) != before {
		t.Fatal("input mutated")
	}
	first.Tools[0].ToolID = "changed"
	first.Tools[0].SuppliedSchemaTokens = 0
	replay, err := AccountToolOverhead(input, overheadWindow)
	if err != nil || replay.Tools[0].ToolID != "a:v1" || replay.Tools[0].SuppliedSchemaTokens != 24 {
		t.Fatalf("aliased report: %+v %v", replay, err)
	}
	// Catalog order does not affect rows or totals.
	input.Requests[0].Tools[0], input.Requests[0].Tools[1] = input.Requests[0].Tools[1], input.Requests[0].Tools[0]
	reordered, err := AccountToolOverhead(input, overheadWindow)
	if err != nil || !reflect.DeepEqual(replay, reordered) {
		t.Fatal("catalog order affects accounting")
	}
}

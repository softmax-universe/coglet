package surface

import (
	"encoding/json"
	"errors"
	"fmt"
	"reflect"
	"strings"
	"testing"
)

func projectedPlanningFixture(t *testing.T) (*ProjectedPlanningCatalog, PlanningPrompt, ProjectedPlanningOptions) {
	t.Helper()
	c, err := NewProjectedPlanningCatalog("rev:1", []ToolDeferralTool{
		{ID: "used", Schema: []byte(" opaque <schema>\n\"雪\" ")},
		{ID: "unused", Schema: []byte("not JSON\n\t\x00 ")},
	})
	if err != nil {
		t.Fatal(err)
	}
	p := PlanningPrompt{
		Identity: "planner", Instructions: "Choose an existing verb.", Kit: []string{"used", "unused"},
		ReplySchema:  PlanningObject(map[string]PlanningJSON{"type": PlanningString("object")}),
		Observations: PlanningObject(map[string]PlanningJSON{"tick": PlanningInt(10)}),
		Events:       PlanningArray(), Goals: PlanningString("observe"), Program: PlanningNull(),
	}
	o := ProjectedPlanningOptions{
		ExpectedRevision: "rev:1", LogicalTime: 10, PreviousLogicalTime: 9,
		Policy: ToolDeferralPolicy{Window: ToolDeferralWindow{Start: 0, End: 10}},
		History: &ToolDeferralHistory{Coverage: ToolDeferralWindow{Start: 0, End: 10}, Complete: true,
			Invocations: []ToolDeferralInvocation{{ID: "call:1", ToolID: "used", Time: 1}}},
		MaxInputBytes: 1_048_576,
	}
	return c, p, o
}

func TestProjectedPlanningStableSystem(t *testing.T) {
	c, p, o := projectedPlanningFixture(t)
	originalSystem, originalUser := p.Build()
	a, err := c.Assemble(p, o)
	if err != nil {
		t.Fatal(err)
	}
	p.Observations = PlanningString("new observation")
	p.Events = PlanningArray(PlanningString("new event"))
	p.Goals = PlanningString("new goal")
	p.Program = PlanningInt(42)
	o.LogicalTime, o.PreviousLogicalTime = 11, 10
	o.RequestFull = []string{"unused"}
	b, err := c.Assemble(p, o)
	if err != nil {
		t.Fatal(err)
	}
	if a.System != originalSystem || a.System != b.System {
		t.Fatal("volatile fields changed system")
	}
	if a.User == b.User || a.User == originalUser {
		t.Fatal("tail not projected")
	}
	if a.Projection.Entries[1].Presentation != ToolDeferralNamesOnly || b.Projection.Entries[1].Presentation != ToolDeferralFull {
		t.Fatal("projection did not change")
	}
	if b.Revision != "rev:1" || b.LogicalTime != 11 {
		t.Fatal("local evidence missing")
	}
}

func TestProjectedPlanningIncompleteHistory(t *testing.T) {
	for _, mode := range []string{"missing", "incomplete", "partial-coverage"} {
		t.Run(mode, func(t *testing.T) {
			c, p, o := projectedPlanningFixture(t)
			switch mode {
			case "missing":
				o.History = nil
			case "incomplete":
				o.History.Complete = false
			case "partial-coverage":
				o.Policy.Window.Start = 0
				o.History.Coverage.Start = 1
			}
			r, err := c.Assemble(p, o)
			if err != nil {
				t.Fatal(err)
			}
			if r.Projection.HistoryEligible {
				t.Fatal("ineligible history marked eligible")
			}
			for _, entry := range r.Projection.Entries {
				if entry.Presentation != ToolDeferralFull || entry.Schema == nil || entry.InvocationCount != nil {
					t.Fatal("incomplete history deferred schema or invented count")
				}
			}
		})
	}
}

func TestProjectedPlanningPinnedExpansion(t *testing.T) {
	original := " \nnot JSON: <>& 雪 \"quoted\"\t\x00 "
	tools := []ToolDeferralTool{{ID: "tool", Schema: []byte(original)}}
	c, err := NewProjectedPlanningCatalog("r1", tools)
	if err != nil {
		t.Fatal(err)
	}
	tools[0].Schema[0] = 'X'
	tools[0].ID = "replacement"
	_, p, o := projectedPlanningFixture(t)
	o.ExpectedRevision = "r1"
	o.History.Invocations = nil
	o.RequestFull = []string{"tool"}
	beforeSystem, beforeUser := p.Build()
	beforeHistory := *o.History
	r, err := c.Assemble(p, o)
	if err != nil {
		t.Fatal(err)
	}
	if len(r.Expansion) != 1 || string(r.Expansion[0].Schema) != original || string(r.Projection.Entries[0].Schema) != original {
		t.Fatal("not pinned original bytes")
	}
	var tail struct {
		Observations struct {
			Catalog []struct {
				ID     string `json:"id"`
				Schema string `json:"schema"`
			} `json:"tool_catalog"`
		} `json:"observations"`
	}
	if err := json.Unmarshal([]byte(r.User), &tail); err != nil {
		t.Fatal(err)
	}
	if tail.Observations.Catalog[0].Schema != original {
		t.Fatal("opaque schema rewritten in prompt")
	}
	r.Expansion[0].Schema[0] = 'Y'
	r.Projection.Entries[0].Schema[0] = 'Z'
	r.Projection.CatalogJSON[0] = '!'
	*r.Projection.Entries[0].InvocationCount = 99
	r2, err := c.Assemble(p, o)
	if err != nil || string(r2.Expansion[0].Schema) != original || *r2.Projection.Entries[0].InvocationCount != 0 {
		t.Fatal("result mutation escaped snapshot", err)
	}
	afterSystem, afterUser := p.Build()
	if beforeSystem != afterSystem || beforeUser != afterUser || !reflect.DeepEqual(beforeHistory, *o.History) || o.RequestFull[0] != "tool" {
		t.Fatal("caller input mutated")
	}
}

func TestProjectedPlanningAtomicRefusal(t *testing.T) {
	cases := []struct {
		name   string
		change func(*ProjectedPlanningOptions)
		want   error
	}{
		{"revision", func(o *ProjectedPlanningOptions) { o.ExpectedRevision = "rev:2" }, ErrProjectedPlanningRevision},
		{"negative-time", func(o *ProjectedPlanningOptions) { o.LogicalTime = -1 }, ErrProjectedPlanningTime},
		{"negative-previous", func(o *ProjectedPlanningOptions) { o.PreviousLogicalTime = -1 }, ErrProjectedPlanningTime},
		{"regression", func(o *ProjectedPlanningOptions) { o.PreviousLogicalTime = 11 }, ErrProjectedPlanningTime},
		{"oversized-time", func(o *ProjectedPlanningOptions) { o.LogicalTime = MaxToolDeferralTime + 1 }, ErrProjectedPlanningTime},
		{"future-policy", func(o *ProjectedPlanningOptions) { o.Policy.Window.End = 11 }, ErrProjectedPlanningTime},
		{"future-coverage", func(o *ProjectedPlanningOptions) { o.History.Coverage.End = 11 }, ErrProjectedPlanningTime},
		{"bad-window", func(o *ProjectedPlanningOptions) { o.Policy.Window.Start = 10 }, ErrToolDeferralInvalidPolicy},
		{"bad-coverage", func(o *ProjectedPlanningOptions) { o.History.Coverage.Start = -1 }, ErrToolDeferralInvalidWindow},
		{"unknown-expansion", func(o *ProjectedPlanningOptions) { o.RequestFull = []string{"used", "unknown"} }, ErrToolDeferralUnknownID},
		{"duplicate-expansion", func(o *ProjectedPlanningOptions) { o.RequestFull = []string{"used", "used"} }, ErrToolDeferralDuplicateID},
		{"bad-incomplete-history", func(o *ProjectedPlanningOptions) { o.History.Complete = false; o.History.Invocations[0].Time = -1 }, ErrToolDeferralEventOutside},
		{"output-overflow", func(o *ProjectedPlanningOptions) { o.MaxInputBytes = 1 }, ErrProjectedPlanningLimit},
		{"zero-limit", func(o *ProjectedPlanningOptions) { o.MaxInputBytes = 0 }, ErrProjectedPlanningLimit},
		{"oversized-limit", func(o *ProjectedPlanningOptions) { o.MaxInputBytes = MaxProjectedPlanningInputBytes + 1 }, ErrProjectedPlanningLimit},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			c, p, o := projectedPlanningFixture(t)
			tc.change(&o)
			r, err := c.Assemble(p, o)
			if !errors.Is(err, tc.want) || !reflect.DeepEqual(r, ProjectedPlanningRequest{}) {
				t.Fatalf("got %#v, %v; want zero, %v", r, err, tc.want)
			}
			// A refusal leaves the pinned catalog usable.
			_, cleanP, cleanO := projectedPlanningFixture(t)
			if _, err := c.Assemble(cleanP, cleanO); err != nil {
				t.Fatal(err)
			}
		})
	}
	c, p, o := projectedPlanningFixture(t)
	r, err := c.Assemble(p, o)
	if err != nil {
		t.Fatal(err)
	}
	o.MaxInputBytes = r.InputBytes
	if _, err := c.Assemble(p, o); err != nil {
		t.Fatal("inclusive byte boundary refused", err)
	}
	o.MaxInputBytes--
	if r, err := c.Assemble(p, o); !errors.Is(err, ErrProjectedPlanningLimit) || !reflect.DeepEqual(r, ProjectedPlanningRequest{}) {
		t.Fatal("byte limit not atomic", err)
	}
	var nilCatalog *ProjectedPlanningCatalog
	if r, err := nilCatalog.Assemble(p, o); !errors.Is(err, ErrProjectedPlanningRevision) || !reflect.DeepEqual(r, ProjectedPlanningRequest{}) {
		t.Fatal("nil catalog did not refuse")
	}
}

func TestProjectedPlanningExactGatewayShape(t *testing.T) {
	c, p, o := projectedPlanningFixture(t)
	r, err := c.Assemble(p, o)
	if err != nil {
		t.Fatal(err)
	}
	wantSystem := `{"identity":"planner","instructions":"Choose an existing verb.","kit":["used","unused"],"reply_schema":{"type":"object"}}`
	wantUser := `{"observations":{"observations":{"tick":10},"tool_catalog":[{"id":"used","schema":" opaque <schema>\n\"雪\" "},{"id":"unused"}]},"events":[],"goals":"observe","program":null}`
	if r.System != wantSystem || r.User != wantUser {
		t.Fatalf("unexpected strings\n%s\n%s", r.System, r.User)
	}
	gateway := r.GatewayInput()
	if !reflect.DeepEqual(gateway, map[string]string{"system": wantSystem, "user": wantUser}) {
		t.Fatal(gateway)
	}
	gateway["system"] = "changed"
	gateway["revision"] = "not gateway input"
	if len(r.GatewayInput()) != 2 || r.GatewayInput()["system"] != wantSystem {
		t.Fatal("gateway map aliased")
	}
	encoded, err := json.Marshal(r.GatewayInput())
	if err != nil {
		t.Fatal(err)
	}
	var decoded map[string]string
	if err := json.Unmarshal(encoded, &decoded); err != nil || len(decoded) != 2 || decoded["user"] != r.User {
		t.Fatal("not exactly two gateway strings", err)
	}
	if r.InputBytes != len(r.System)+len(r.User) || r.Projection.Accounting.PresentedBytes != len(r.Projection.CatalogJSON) || r.Projection.Accounting.MeasuredProviderSavings != nil {
		t.Fatal("incorrect byte accounting")
	}
	if strings.Contains(r.System, "tool_catalog") || strings.Contains(r.User, "rev:1") {
		t.Fatal("local metadata leaked")
	}
}

func ExampleProjectedPlanningCatalog_Assemble() {
	catalog, err := NewProjectedPlanningCatalog("kit:1", []ToolDeferralTool{
		{ID: "look", Schema: []byte(`{"type":"object"}`)},
	})
	if err != nil {
		panic(err)
	}
	request, err := catalog.Assemble(PlanningPrompt{
		Identity: "scout", Instructions: "Use only granted verbs.", Kit: []string{"look"},
		Observations: PlanningString("room"),
	}, ProjectedPlanningOptions{
		ExpectedRevision: "kit:1", LogicalTime: 10, PreviousLogicalTime: 0,
		Policy:        ToolDeferralPolicy{Window: ToolDeferralWindow{Start: 0, End: 10}},
		History:       &ToolDeferralHistory{Coverage: ToolDeferralWindow{Start: 0, End: 10}, Complete: true},
		MaxInputBytes: 4096,
	})
	if err != nil {
		panic(err)
	}
	// Pass only request.GatewayInput() to the existing gateway, not request.
	fmt.Println(len(request.GatewayInput()), request.Projection.Entries[0].Presentation)
	// Output: 2 names_only
}

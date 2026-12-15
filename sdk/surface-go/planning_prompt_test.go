package surface_test

import (
	"strconv"
	"strings"
	"testing"
	"unicode/utf8"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

// Literal expected strings shared with PlanningPromptTests.swift.
const (
	expectedSystemWalkLook = `{"identity":"planner é","instructions":"Use the kit. Return only the fixed reply schema.","kit":["walk","look"],"reply_schema":{"required":["steps"],"type":"object"}}`
	expectedUserTick1      = `{"observations":{"tick":1},"events":[1],"goals":["goal 1"],"program":{"cursor":1}}`
	expectedUserTick2      = `{"observations":{"tick":2},"events":[2],"goals":["goal 2"],"program":{"cursor":2}}`
	expectedSystemEscaped  = `{"identity":"planner é","instructions":"Say \"hi\".\nThen plan.","kit":["walk","look"],"reply_schema":{"nested":{"a":"café","z":"line\nnext","é":"ok"},"quote":"say \"hi\"","type":"object"}}`
)

func walkLookPrompt(n int64) surface.PlanningPrompt {
	return surface.PlanningPrompt{
		Identity:     "planner é",
		Instructions: "Use the kit. Return only the fixed reply schema.",
		Kit:          []string{"walk", "look"},
		ReplySchema: surface.PlanningObject(map[string]surface.PlanningJSON{
			"type":     surface.PlanningString("object"),
			"required": surface.PlanningArray(surface.PlanningString("steps")),
		}),
		Observations: surface.PlanningObject(map[string]surface.PlanningJSON{"tick": surface.PlanningInt(n)}),
		Events:       surface.PlanningArray(surface.PlanningInt(n)),
		Goals:        surface.PlanningArray(surface.PlanningString("goal " + strconv.FormatInt(n, 10))),
		Program:      surface.PlanningObject(map[string]surface.PlanningJSON{"cursor": surface.PlanningInt(n)}),
	}
}

func TestPlanningPromptVolatileTailPreservesExactSystemBytes(t *testing.T) {
	aSys, aUser := walkLookPrompt(1).Build()
	bSys, bUser := walkLookPrompt(2).Build()
	if aSys != bSys {
		t.Fatalf("system bytes changed with tail:\n%s\n%s", aSys, bSys)
	}
	if aSys != expectedSystemWalkLook {
		t.Fatalf("system\n got %s\nwant %s", aSys, expectedSystemWalkLook)
	}
	if aUser != expectedUserTick1 {
		t.Fatalf("user1\n got %s\nwant %s", aUser, expectedUserTick1)
	}
	if bUser != expectedUserTick2 {
		t.Fatalf("user2\n got %s\nwant %s", bUser, expectedUserTick2)
	}
	if aUser == bUser {
		t.Fatal("volatile tails must change user bytes")
	}
}

func TestPlanningPromptKitOrderAndSchemaChangesAlterSystem(t *testing.T) {
	walkLook, _ := walkLookPrompt(1).Build()
	lookWalk := walkLookPrompt(1)
	lookWalk.Kit = []string{"look", "walk"}
	lookSys, _ := lookWalk.Build()
	if walkLook == lookSys {
		t.Fatal("kit order must change system bytes")
	}
	if lookSys == expectedSystemWalkLook {
		t.Fatal("reversed kit must not match walk/look golden")
	}
	schema := walkLookPrompt(1)
	schema.ReplySchema = surface.PlanningObject(map[string]surface.PlanningJSON{
		"type":     surface.PlanningString("object"),
		"required": surface.PlanningArray(surface.PlanningString("acts")),
	})
	schemaSys, schemaUser := schema.Build()
	if schemaSys == walkLook {
		t.Fatal("schema change must change system bytes")
	}
	_, user1 := walkLookPrompt(1).Build()
	if schemaUser != user1 {
		t.Fatal("schema change must leave user bytes unchanged")
	}
}

func TestPlanningPromptUTF8EscapingAndNestedSchemaHaveDeterministicBytes(t *testing.T) {
	p := surface.PlanningPrompt{
		Identity:     "planner é",
		Instructions: "Say \"hi\".\nThen plan.",
		Kit:          []string{"walk", "look"},
		ReplySchema: surface.PlanningObject(map[string]surface.PlanningJSON{
			"type": surface.PlanningString("object"),
			"nested": surface.PlanningObject(map[string]surface.PlanningJSON{
				"z": surface.PlanningString("line\nnext"),
				"a": surface.PlanningString("café"),
				"é": surface.PlanningString("ok"),
			}),
			"quote": surface.PlanningString("say \"hi\""),
		}),
		Observations: surface.PlanningObject(map[string]surface.PlanningJSON{"tick": surface.PlanningInt(1)}),
		Events:       surface.PlanningArray(surface.PlanningInt(1)),
		Goals:        surface.PlanningArray(surface.PlanningString("goal 1")),
		Program:      surface.PlanningObject(map[string]surface.PlanningJSON{"cursor": surface.PlanningInt(1)}),
	}
	sys, user := p.Build()
	if sys != expectedSystemEscaped {
		t.Fatalf("escaped system\n got %s\nwant %s", sys, expectedSystemEscaped)
	}
	if user != expectedUserTick1 {
		t.Fatalf("escaped user\n got %s\nwant %s", user, expectedUserTick1)
	}
	again, _ := p.Build()
	if again != sys {
		t.Fatal("nested schema encoding must be stable")
	}
}

func TestPlanningPromptBuilderReturnsExactlySystemAndUserStrings(t *testing.T) {
	in := walkLookPrompt(1).GatewayInput()
	if len(in) != 2 {
		t.Fatalf("gateway shape must have exactly two keys, got %d", len(in))
	}
	sys, okS := in["system"]
	user, okU := in["user"]
	if !okS || !okU {
		t.Fatalf("gateway keys = %v", in)
	}
	if sys != expectedSystemWalkLook || user != expectedUserTick1 {
		t.Fatalf("gateway strings\n system %s\n user %s", sys, user)
	}
	for k := range in {
		if k != "system" && k != "user" {
			t.Fatalf("unexpected gateway key %q", k)
		}
	}
}

func TestPlanningPromptInvalidUTF8BecomesReplacementCharacter(t *testing.T) {
	p := walkLookPrompt(1)
	p.Identity = "bad\xff"
	sys, _ := p.Build()
	if !strings.HasPrefix(sys, "{\"identity\":\"bad\ufffd\",") || !utf8.ValidString(sys) {
		t.Fatalf("invalid input bytes must emit valid UTF-8 replacement: %q", sys)
	}
}

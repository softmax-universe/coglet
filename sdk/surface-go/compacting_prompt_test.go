package surface_test

import (
	"bytes"
	"encoding/json"
	"errors"
	"os"
	"os/exec"
	"reflect"
	"strings"
	"testing"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

const prose = "old e\u0301 notes\n"
const retained = "KEEP\r\n"
const digest = "digest\n"

func planning(goal string) surface.PlanningPrompt {
	return surface.PlanningPrompt{Identity: "é agent", Instructions: "fixed", Kit: []string{"read", "act"},
		ReplySchema:  surface.PlanningObject(map[string]surface.PlanningJSON{"type": surface.PlanningString("object")}),
		Observations: surface.PlanningString("now"), Events: surface.PlanningArray(), Goals: surface.PlanningString(goal)}
}

func compacting(t *testing.T, limit int, stage bool) surface.CompactingPrompt {
	t.Helper()
	c, err := surface.NewPrefixCompaction(prose+retained, len(prose), 10, 100, 9000)
	if err != nil {
		t.Fatal(err)
	}
	system, _ := planning("first").Build()
	p, err := surface.NewCompactingPrompt(c, system, limit)
	if err != nil {
		t.Fatal(err)
	}
	if stage {
		if err := p.Stage(11, surface.PrefixSummary{Binding: p.Binding(), Text: digest}); err != nil {
			t.Fatal(err)
		}
	}
	return p
}

func occupancy(used uint64) surface.PrefixOccupancy {
	return surface.PrefixOccupancy{Used: used, Capacity: 100}
}

func TestCompactingPromptWarmBytesAcrossTailChanges(t *testing.T) {
	p := compacting(t, surface.MaxCompactingPromptInputBytes, true)
	system, _ := planning("first").Build()
	job := p.Snapshot().Controller.Staged
	for i, goal := range []string{"first", "é", "e\u0301\nnew"} {
		_, tail := planning(goal).Build()
		a, err := p.Assemble(uint64(11+i), occupancy(89), tail)
		if err != nil {
			t.Fatal(err)
		}
		want := map[string]string{"system": prose + retained + system, "user": tail}
		if a.Decision != surface.PrefixCompactionPreserved || !reflect.DeepEqual(a.GatewayInput(), want) {
			t.Fatal("warm bytes changed")
		}
		if !reflect.DeepEqual(job, p.Snapshot().Controller.Staged) || p.Binding().Generation != 0 {
			t.Fatal("warm work consumed")
		}
		// Returned maps are not retained by the assembler or assembly.
		a.GatewayInput()["system"] = "changed"
		if !reflect.DeepEqual(a.GatewayInput(), want) {
			t.Fatal("map aliased")
		}
	}
}

func TestCompactingPromptExpiryAndInclusiveCeiling(t *testing.T) {
	for _, trigger := range []struct{ now, used uint64 }{{100, 0}, {12, 90}, {12, 100}} {
		p := compacting(t, surface.MaxCompactingPromptInputBytes, true)
		old := *p.Snapshot().Controller.Staged
		a, err := p.Assemble(trigger.now, occupancy(trigger.used), "tail")
		if err != nil {
			t.Fatal(err)
		}
		system, _ := planning("first").Build()
		if a.Decision != surface.PrefixCompactionActivated || a.GatewayInput()["system"] != digest+retained+system {
			t.Fatal("activation bytes")
		}
		if p.Binding().Generation != 1 || p.Snapshot().Controller.Staged != nil {
			t.Fatal("not consumed once")
		}
		before := p.Snapshot()
		if err := p.Stage(trigger.now, old); !errors.Is(err, surface.ErrPrefixCompactionBinding) {
			t.Fatal("stale binding accepted")
		}
		if !reflect.DeepEqual(before, p.Snapshot()) {
			t.Fatal("failed stage mutated")
		}
		a, err = p.Assemble(101, occupancy(90), "next")
		if err != nil || a.GatewayInput() != nil || a.Decision != surface.PrefixCompactionNeedsSummary {
			t.Fatal("work reused")
		}
		if err := p.SetExpiry(101, 200); err != nil {
			t.Fatal(err)
		}
		a, err = p.Assemble(102, occupancy(89), "next")
		if err != nil || a.Decision != surface.PrefixCompactionPreserved || a.GatewayInput()["system"] != digest+retained+system {
			t.Fatal("expiry update")
		}
	}
}

func TestCompactingPromptMissingSummaryHasNoGatewayInput(t *testing.T) {
	for _, trigger := range []struct{ now, used uint64 }{{100, 0}, {12, 90}} {
		p := compacting(t, surface.MaxCompactingPromptInputBytes, false)
		a, err := p.Assemble(trigger.now, occupancy(trigger.used), "small")
		if err != nil || a.Decision != surface.PrefixCompactionNeedsSummary || a.GatewayInput() != nil {
			t.Fatal("fallback request")
		}
		if p.Snapshot().Controller.LastMS != trigger.now || p.Binding().Generation != 0 {
			t.Fatal("observation not committed")
		}
		if err := p.Stage(trigger.now, surface.PrefixSummary{Binding: p.Binding(), Text: digest}); err != nil {
			t.Fatal(err)
		}
		a, err = p.Assemble(trigger.now, occupancy(trigger.used), "small")
		if err != nil || a.Decision != surface.PrefixCompactionActivated || a.GatewayInput() == nil {
			t.Fatal("explicit work not used")
		}
	}
}

func TestCompactingPromptOversizeActivationIsAtomic(t *testing.T) {
	system, _ := planning("first").Build()
	limit := len(digest + retained + system + "é")
	for _, now := range []uint64{12, 100} {
		p := compacting(t, limit, true)
		before := p.Snapshot()
		a, err := p.Assemble(now, occupancy(90), "éx")
		if !errors.Is(err, surface.ErrCompactingPromptLimit) || a.GatewayInput() != nil {
			t.Fatal("oversize accepted")
		}
		if !reflect.DeepEqual(before, p.Snapshot()) {
			t.Fatal("oversize consumed activation")
		}
		a, err = p.Assemble(now, occupancy(90), "é")
		if err != nil || a.Decision != surface.PrefixCompactionActivated || a.GatewayInput()["user"] != "é" {
			t.Fatal("inclusive byte limit")
		}
	}
}

func TestCompactingPromptRestoredRequestIsIdentical(t *testing.T) {
	p := compacting(t, surface.MaxCompactingPromptInputBytes, true)
	for _, step := range []struct{ now, used uint64 }{{11, 89}, {99, 89}, {100, 89}, {101, 90}} {
		encoded, err := json.Marshal(p.Snapshot())
		if err != nil {
			t.Fatal(err)
		}
		var snapshot surface.CompactingPromptSnapshot
		if err := json.Unmarshal(encoded, &snapshot); err != nil {
			t.Fatal(err)
		}
		restored, err := surface.RestoreCompactingPrompt(snapshot)
		if err != nil {
			t.Fatal(err)
		}
		left, le := p.Assemble(step.now, occupancy(step.used), "e\u0301 tail")
		right, re := restored.Assemble(step.now, occupancy(step.used), "e\u0301 tail")
		if le != nil || re != nil || left.Decision != right.Decision || !reflect.DeepEqual(left.GatewayInput(), right.GatewayInput()) || !reflect.DeepEqual(p.Snapshot(), restored.Snapshot()) {
			t.Fatal("restore differs")
		}
	}
}

func TestCompactingPromptRefusals(t *testing.T) {
	p := compacting(t, surface.MaxCompactingPromptInputBytes, true)
	for _, bad := range []struct {
		now  uint64
		used uint64
		tail string
	}{
		{10, 89, ""}, {100, 101, ""}, {100, 89, string([]byte{0xff})}, {100, 89, strings.Repeat("x", surface.MaxCompactingPromptInputBytes+1)},
	} {
		before := p.Snapshot()
		a, err := p.Assemble(bad.now, occupancy(bad.used), bad.tail)
		if err == nil || a.GatewayInput() != nil || !reflect.DeepEqual(before, p.Snapshot()) {
			t.Fatal("invalid assembly not atomic")
		}
	}
	for _, change := range []func(*surface.CompactingPromptSnapshot){
		func(s *surface.CompactingPromptSnapshot) { s.Version++ },
		func(s *surface.CompactingPromptSnapshot) { s.InputByteLimit = 0 },
		func(s *surface.CompactingPromptSnapshot) {
			s.InputByteLimit = surface.MaxCompactingPromptInputBytes + 1
		},
		func(s *surface.CompactingPromptSnapshot) { s.StableSystem = string([]byte{0xff}) },
		func(s *surface.CompactingPromptSnapshot) {
			s.StableSystem = strings.Repeat("s", surface.MaxCompactingPromptInputBytes+1)
		},
		func(s *surface.CompactingPromptSnapshot) { s.Controller.SourceCutBytes = 1 },
		func(s *surface.CompactingPromptSnapshot) { s.Controller.Staged.Text = "" },
	} {
		s := p.Snapshot()
		change(&s)
		if _, err := surface.RestoreCompactingPrompt(s); err == nil {
			t.Fatal("corrupt snapshot accepted")
		}
	}
	var zero surface.CompactingPrompt
	a, err := zero.Assemble(0, occupancy(0), "")
	if err == nil || a.GatewayInput() != nil {
		t.Fatal("zero accepted")
	}
	var nilPrompt *surface.CompactingPrompt
	if _, err := nilPrompt.Assemble(0, occupancy(0), ""); err == nil {
		t.Fatal("nil accepted")
	}
}

// Exercise the public composed interface in an actual subprocess. It collects
// and validates the whole result before publishing; malformed private tails
// produce neither a partial request on stdout nor payload-bearing diagnostics.
func TestCompactingPromptSubprocess(t *testing.T) {
	if mode := os.Getenv("COGLET_COMPACTING_PROMPT_TEST"); mode != "" {
		p := compacting(t, surface.MaxCompactingPromptInputBytes, true)
		tail := "normal"
		if mode == "invalid" {
			tail = "PRIVATE-TAIL" + string([]byte{0xff})
		}
		a, err := p.Assemble(100, occupancy(89), tail)
		if err != nil {
			os.Stderr.WriteString(err.Error())
			os.Exit(2)
		}
		if err := json.NewEncoder(os.Stdout).Encode(a.GatewayInput()); err != nil {
			os.Exit(3)
		}
		os.Exit(0)
	}
	for _, mode := range []string{"valid", "invalid"} {
		cmd := exec.Command(os.Args[0], "-test.run=^TestCompactingPromptSubprocess$")
		cmd.Env = append(os.Environ(), "COGLET_COMPACTING_PROMPT_TEST="+mode)
		var out, diagnostic bytes.Buffer
		cmd.Stdout = &out
		cmd.Stderr = &diagnostic
		err := cmd.Run()
		if mode == "invalid" {
			if err == nil || out.Len() != 0 || strings.Contains(diagnostic.String(), "PRIVATE") {
				t.Fatal("private partial output")
			}
		} else {
			var input map[string]string
			if err != nil || json.Unmarshal(out.Bytes(), &input) != nil || len(input) != 2 || input["user"] != "normal" {
				t.Fatal("subprocess request failed")
			}
		}
	}
}

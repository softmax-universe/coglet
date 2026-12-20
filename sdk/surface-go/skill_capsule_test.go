package surface

import (
	"bytes"
	"encoding/json"
	"fmt"
	"reflect"
	"strings"
	"testing"
)

const skillCapsuleFixture = `{
 "sourceSkill":"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
 "parameters":{"item":"string"},"bindings":{"item":"oak"},
 "steps":[
  {"region":{"op":"inventory.select","args":{"record":{"item":{"param":"item"}}},
   "pre":[{"path":["available"],"equals":{"param":"item"}},{"path":["ready"],"equals":{"literal":true}}],
   "writes":[{"path":["selected"],"value":{"param":"item"}}],"post":[{"path":["selected"],"equals":{"param":"item"}}]},
   "recorded":{"args":{"item":"oak"},"before":{"available":"oak","selected":null,"staged":null,"ready":true},"after":{"available":"oak","selected":"oak","staged":null,"ready":true}}},
  {"region":{"op":"inventory.stage","args":{"record":{"item":{"state":["selected"]}}},
   "pre":[{"path":["selected"],"equals":{"param":"item"}}],
   "writes":[{"path":["staged"],"value":{"state":["selected"]}}],"post":[{"path":["staged"],"equals":{"param":"item"}}]},
   "recorded":{"args":{"item":"oak"},"before":{"available":"oak","selected":"oak","staged":null,"ready":true},"after":{"available":"oak","selected":"oak","staged":"oak","ready":true}}}
 ],"residual":{"op":"llm.complete","instructions":"Reconsider the source skill using the current inventory observation."}}
`

var skillCapsuleInitial = []byte(`{"available":"birch","selected":null,"staged":null,"ready":true}`)

func skillCapsuleCompile(t *testing.T) *SkillCapsule {
	t.Helper()
	c, e := CompileSkillCapsule([]byte(skillCapsuleFixture))
	if e != nil {
		t.Fatal(e)
	}
	return c
}
func skillCapsuleReplay(t *testing.T, c *SkillCapsule, params, state []byte) *SkillCapsuleResult {
	t.Helper()
	r, e := c.Replay(params, state)
	if e != nil {
		t.Fatal(e)
	}
	return r
}
func skillCapsuleMutate(t *testing.T, f func(map[string]any)) []byte {
	t.Helper()
	var m map[string]any
	if e := json.Unmarshal([]byte(skillCapsuleFixture), &m); e != nil {
		t.Fatal(e)
	}
	f(m)
	b, e := json.Marshal(m)
	if e != nil {
		t.Fatal(e)
	}
	return b
}
func skillCapsuleStep(m map[string]any, i int) map[string]any {
	return m["steps"].([]any)[i].(map[string]any)
}
func skillCapsuleRegionAt(m map[string]any, i int) map[string]any {
	return skillCapsuleStep(m, i)["region"].(map[string]any)
}
func TestSkillCapsuleCompileRecordedTrace(t *testing.T) {
	data := []byte(skillCapsuleFixture)
	before := bytes.Clone(data)
	c, e := CompileSkillCapsule(data)
	if e != nil {
		t.Fatal(e)
	}
	// Independently computed with the Node canonical digest helper.
	const traceHash = "sha256:c38314738ccd3fb4fce7118635a26a4a786b68621e77afbe9d2433eaf312800a"
	if c.TraceDigest() != traceHash {
		t.Fatalf("trace digest %s", c.TraceDigest())
	}
	if !bytes.Equal(data, before) {
		t.Fatal("compile mutated archive")
	}
	for i := range data {
		data[i] = ' '
	}
	r := skillCapsuleReplay(t, c, []byte(`{"item":"oak"}`), []byte(`{"available":"oak","selected":null,"staged":null,"ready":true}`))
	if r.Status != "completed" || len(r.Actions) != 2 || r.State["staged"] != "oak" {
		t.Fatalf("%+v", r)
	}
}
func TestSkillCapsuleNewParametersZeroModelRequests(t *testing.T) {
	c := skillCapsuleCompile(t)
	initial := bytes.Clone(skillCapsuleInitial)
	params := []byte(`{"item":"birch"}`)
	r := skillCapsuleReplay(t, c, params, initial)
	// There is intentionally no provider, adapter, IO or dispatch callback in the API.
	if r.Residual != nil || r.Status != "completed" || r.State["selected"] != "birch" || r.State["staged"] != "birch" || len(r.Actions) != 2 {
		t.Fatalf("%+v", r)
	}
	for _, a := range r.Actions {
		if a.Op == "llm.complete" || !reflect.DeepEqual(a.Args, map[string]any{"item": "birch"}) {
			t.Fatalf("%+v", a)
		}
	}
	if !bytes.Equal(initial, skillCapsuleInitial) || string(params) != `{"item":"birch"}` {
		t.Fatal("mutated input")
	}
	r.State["selected"] = "mutation"
	r.Actions[0].Args.(map[string]any)["item"] = "mutation"
	again := skillCapsuleReplay(t, c, params, initial)
	if again.State["selected"] != "birch" || again.Actions[0].Args.(map[string]any)["item"] != "birch" {
		t.Fatal("result aliases capsule")
	}
}
func TestSkillCapsuleGuardTripPreservesState(t *testing.T) {
	c := skillCapsuleCompile(t)
	initial := []byte(`{"available":"birch","selected":null,"staged":null,"ready":false}`)
	r := skillCapsuleReplay(t, c, []byte(`{"item":"birch"}`), initial)
	if r.Status != "residual" || len(r.Actions) != 0 || r.Residual.Reason != "precondition" || r.Residual.Region != 0 || r.Residual.Op != "llm.complete" || r.Residual.SourceSkill != c.trace["sourceSkill"] || r.Residual.Instructions == "" {
		t.Fatalf("%+v", r)
	}
	want, _ := capsuleDecode(initial)
	if !reflect.DeepEqual(r.State, want) {
		t.Fatal("refusal committed writes")
	}
	// This postcondition succeeds for the archived oak invocation, but refuses a
	// new birch binding. The second region's writes must roll back atomically.
	changed := skillCapsuleMutate(t, func(m map[string]any) {
		skillCapsuleRegionAt(m, 1)["post"] = []any{map[string]any{"path": []any{"staged"}, "equals": map[string]any{"literal": "oak"}}}
	})
	late, e := CompileSkillCapsule(changed)
	if e != nil {
		t.Fatal(e)
	}
	r = skillCapsuleReplay(t, late, []byte(`{"item":"birch"}`), skillCapsuleInitial)
	if r.Residual.Reason != "postcondition" || r.Residual.Region != 1 || len(r.Actions) != 1 || r.State["selected"] != "birch" || r.State["staged"] != nil {
		t.Fatalf("%+v", r)
	}
	r.Residual.State["selected"] = "mutation"
	r.Residual.Params["item"] = "mutation"
	if r.State["selected"] != "birch" || r.Actions[0].Args.(map[string]any)["item"] != "birch" {
		t.Fatal("handoff aliases committed state")
	}
}
func TestSkillCapsuleRejectsUnparameterizedOrInvalidDigest(t *testing.T) {
	cases := map[string]func(map[string]any){
		"no parameters": func(m map[string]any) { m["parameters"] = map[string]any{}; m["bindings"] = map[string]any{} },
		"unused slot": func(m map[string]any) {
			m["parameters"].(map[string]any)["extra"] = "string"
			m["bindings"].(map[string]any)["extra"] = "x"
		},
		"bad digest":       func(m map[string]any) { m["sourceSkill"] = "sha256:bad" },
		"uppercase digest": func(m map[string]any) { m["sourceSkill"] = "sha256:" + strings.Repeat("A", 64) },
		"wrong bindings":   func(m map[string]any) { m["bindings"].(map[string]any)["item"] = 42 },
		"unknown param":    func(m map[string]any) { skillCapsuleRegionAt(m, 0)["args"] = map[string]any{"param": "absent"} },
	}
	for name, f := range cases {
		t.Run(name, func(t *testing.T) {
			if _, e := CompileSkillCapsule(skillCapsuleMutate(t, f)); e == nil {
				t.Fatal("accepted")
			}
		})
	}
	c := skillCapsuleCompile(t)
	for _, p := range []string{`{}`, `{"item":1}`, `{"item":"oak","extra":"x"}`, `null`, `{"item":"oak","item":"oak"}`} {
		if r, e := c.Replay([]byte(p), skillCapsuleInitial); e == nil || r != nil {
			t.Fatalf("accepted %s", p)
		}
	}
}
func TestSkillCapsuleReplayDeterministic(t *testing.T) {
	c := skillCapsuleCompile(t)
	first := skillCapsuleReplay(t, c, []byte(`{"item":"birch"}`), skillCapsuleInitial)
	for i := 0; i < 20; i++ {
		other := skillCapsuleReplay(t, c, []byte(`{"item":"birch"}`), skillCapsuleInitial)
		if !reflect.DeepEqual(first, other) {
			t.Fatal("nondeterministic replay")
		}
	}
	// Node-computed hash of the resulting snapshot (sorted object keys).
	if first.StateHash != "sha256:7c60eedb7e413e21207aad8b592c982ce7341366bb778340b6d38bd18e954bec" {
		t.Fatal(first.StateHash)
	}
}
func TestSkillCapsuleTraceRefusals(t *testing.T) {
	cases := map[string]func(map[string]any){
		"empty":            func(m map[string]any) { m["steps"] = []any{} },
		"one step":         func(m map[string]any) { m["steps"] = m["steps"].([]any)[:1] },
		"missing snapshot": func(m map[string]any) { delete(skillCapsuleStep(m, 0)["recorded"].(map[string]any), "after") },
		"wrong args":       func(m map[string]any) { skillCapsuleStep(m, 0)["recorded"].(map[string]any)["args"] = nil },
		"wrong after": func(m map[string]any) {
			skillCapsuleStep(m, 0)["recorded"].(map[string]any)["after"] = map[string]any{}
		},
		"nonobject state": func(m map[string]any) { skillCapsuleStep(m, 0)["recorded"].(map[string]any)["before"] = []any{} },
		"discontinuous": func(m map[string]any) {
			skillCapsuleStep(m, 1)["recorded"].(map[string]any)["before"].(map[string]any)["ready"] = false
		},
		"missing guard": func(m map[string]any) { skillCapsuleRegionAt(m, 0)["pre"] = []any{} },
		"eval":          func(m map[string]any) { skillCapsuleRegionAt(m, 0)["args"] = map[string]any{"js": "process.exit()"} },
		"extra expression tag": func(m map[string]any) {
			skillCapsuleRegionAt(m, 0)["args"] = map[string]any{"param": "item", "literal": 0}
		},
		"extra field":    func(m map[string]any) { m["code"] = "eval" },
		"empty fallback": func(m map[string]any) { m["residual"].(map[string]any)["instructions"] = "  " },
		"bad residual":   func(m map[string]any) { m["residual"].(map[string]any)["op"] = "manage.patch" },
	}
	for _, op := range []string{"manage.patch", "factory.request", "llm.complete", "fs", "inventory.bad-op"} {
		op := op
		cases[op] = func(m map[string]any) { skillCapsuleRegionAt(m, 0)["op"] = op }
	}
	for _, n := range []string{"__proto__", "constructor", "prototype", "1invalid"} {
		n := n
		cases[n] = func(m map[string]any) {
			skillCapsuleRegionAt(m, 0)["writes"].([]any)[0].(map[string]any)["path"] = []any{n}
		}
	}
	for name, f := range cases {
		t.Run(name, func(t *testing.T) {
			if _, e := CompileSkillCapsule(skillCapsuleMutate(t, f)); e == nil {
				t.Fatal("accepted")
			}
		})
	}
	for _, raw := range []string{strings.Replace(skillCapsuleFixture, `"item":"string"`, `"item":"string","\u0069tem":"string"`, 1), skillCapsuleFixture + `{}`, strings.Replace(skillCapsuleFixture, "oak", `\ud800`, 1), strings.Replace(skillCapsuleFixture, "oak", string([]byte{0xff}), 1)} {
		if _, e := CompileSkillCapsule([]byte(raw)); e == nil {
			t.Fatal("accepted malformed JSON")
		}
	}
}
func TestSkillCapsuleLimits(t *testing.T) {
	c := skillCapsuleCompile(t)
	for _, b := range [][]byte{bytes.Repeat([]byte{' '}, 65537), []byte(`null`), []byte(`[]`), []byte(strings.Repeat("[", 130) + strings.Repeat("]", 130))} {
		if r, e := c.Replay([]byte(`{"item":"oak"}`), b); e == nil || r != nil {
			t.Fatal("accepted invalid state")
		}
	}
	if _, e := new(SkillCapsule).Replay([]byte(`{}`), []byte(`{}`)); e == nil {
		t.Fatal("zero value")
	}
	cases := map[string]func(map[string]any){
		"regions": func(m map[string]any) {
			s := m["steps"].([]any)
			for len(s) < 65 {
				s = append(s, s[1])
			}
			m["steps"] = s
		},
		"parameters": func(m map[string]any) {
			for i := 0; i < 33; i++ {
				k := fmt.Sprintf("slot%d", i)
				m["parameters"].(map[string]any)[k] = "string"
				m["bindings"].(map[string]any)[k] = "x"
			}
		},
		"guards": func(m map[string]any) {
			r := skillCapsuleRegionAt(m, 0)
			g := r["pre"].([]any)
			for len(g) < 33 {
				g = append(g, g[0])
			}
			r["pre"] = g
		},
		"writes": func(m map[string]any) {
			r := skillCapsuleRegionAt(m, 0)
			g := r["writes"].([]any)
			for len(g) < 33 {
				g = append(g, g[0])
			}
			r["writes"] = g
		},
		"path": func(m map[string]any) {
			p := []any{}
			for i := 0; i < 17; i++ {
				p = append(p, "a")
			}
			skillCapsuleRegionAt(m, 0)["writes"].([]any)[0].(map[string]any)["path"] = p
		},
		"expression": func(m map[string]any) {
			var e any = map[string]any{"param": "item"}
			for i := 0; i < 17; i++ {
				e = map[string]any{"record": map[string]any{"a": e}}
			}
			skillCapsuleRegionAt(m, 0)["args"] = e
		},
		"instructions": func(m map[string]any) { m["residual"].(map[string]any)["instructions"] = strings.Repeat("a", 4001) },
		"bytes": func(m map[string]any) {
			skillCapsuleStep(m, 0)["recorded"].(map[string]any)["args"] = strings.Repeat("a", 65536)
		},
	}
	for name, f := range cases {
		t.Run(name, func(t *testing.T) {
			if _, e := CompileSkillCapsule(skillCapsuleMutate(t, f)); e == nil {
				t.Fatal("accepted overflow")
			}
		})
	}
	// Exact raw-byte limit is inclusive; one byte beyond refuses, even whitespace.
	padded := append([]byte(skillCapsuleFixture), bytes.Repeat([]byte{' '}, 65536-len(skillCapsuleFixture))...)
	if _, e := CompileSkillCapsule(padded); e != nil {
		t.Fatal(e)
	}
	if _, e := CompileSkillCapsule(append(padded, ' ')); e == nil {
		t.Fatal("accepted 65537")
	}
	// Maximum residual UTF-16 length is inclusive.
	data := skillCapsuleMutate(t, func(m map[string]any) { m["residual"].(map[string]any)["instructions"] = strings.Repeat("😀", 2000) })
	if _, e := CompileSkillCapsule(data); e != nil {
		t.Fatal(e)
	}
}

func TestSkillCapsuleExpandedArgumentsAtomic(t *testing.T) {
	trace := `{"sourceSkill":"sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc","parameters":{"value":"string"},"bindings":{"value":"small"},"steps":[],"residual":{"op":"llm.complete","instructions":"Resolve the mismatched observation."}}`
	var m map[string]any
	_ = json.Unmarshal([]byte(trace), &m)
	region := map[string]any{"op": "offline.copy", "args": map[string]any{"record": map[string]any{"first": map[string]any{"param": "value"}, "second": map[string]any{"param": "value"}}}, "pre": []any{map[string]any{"path": []any{"ready"}, "equals": map[string]any{"literal": true}}}, "post": []any{map[string]any{"path": []any{"ready"}, "equals": map[string]any{"literal": true}}}, "writes": []any{map[string]any{"path": []any{"value"}, "value": map[string]any{"param": "value"}}}}
	before := map[string]any{"ready": true}
	after := map[string]any{"ready": true, "value": "small"}
	args := map[string]any{"first": "small", "second": "small"}
	m["steps"] = []any{map[string]any{"region": region, "recorded": map[string]any{"args": args, "before": before, "after": after}}, map[string]any{"region": region, "recorded": map[string]any{"args": args, "before": after, "after": after}}}
	data, _ := json.Marshal(m)
	c, e := CompileSkillCapsule(data)
	if e != nil {
		t.Fatal(e)
	}
	for _, n := range []int{32750, 35000} {
		p, _ := json.Marshal(map[string]string{"value": strings.Repeat("v", n)})
		r := skillCapsuleReplay(t, c, p, []byte(`{"ready":true}`))
		if n == 32750 {
			if r.Status != "completed" {
				t.Fatal(r)
			}
		} else if r.Status != "residual" || r.Residual.Reason != "state binding" || len(r.Actions) != 0 || len(r.State) != 1 {
			t.Fatalf("%+v", r)
		}
	}
}

func TestSkillCapsuleCanonicalStringEscapes(t *testing.T) {
	c := skillCapsuleCompile(t)
	for _, tc := range []struct{ state, hash string }{
		{`{"v":7,"note":"\\u2028"}`, "sha256:f55c6abf39cae2bd4bca1d8b7c24be45ffd68211c317629fb757f65d0587e17b"},
		{`{"v":7,"note":"\\u2029"}`, "sha256:71e6fd2c2eb77f2249328ea72a4a9b7e6a7f9b43a672712d00bac53af6e16d29"},
	} {
		r := skillCapsuleReplay(t, c, []byte(`{"item":"birch"}`), []byte(tc.state))
		if r.StateHash != tc.hash {
			t.Fatalf("Node digest mismatch: %s", r.StateHash)
		}
	}
	for _, s := range []string{"\u2028", "\u2029", `\u2028`, `\u2029`, "\t", "\x00", "\b\f\n\r", `\"<>`} {
		encoded := capsuleString(s)
		var got string
		if e := json.Unmarshal([]byte(encoded), &got); e != nil || got != s {
			t.Fatalf("string changed: %q => %q (%v)", s, encoded, e)
		}
	}
}

func TestSkillCapsuleExpandedInputRefusal(t *testing.T) {
	c := skillCapsuleCompile(t)
	state := []byte(`{"v":[` + strings.Repeat(`1e20,`, 8400) + `0]}`)
	if len(state) >= 65536 {
		t.Fatal("probe must fit raw byte budget")
	}
	if r, e := c.Replay([]byte(`{"item":"birch"}`), state); e == nil || r != nil {
		t.Fatal("accepted expanded oversized snapshot")
	}
}

func TestSkillCapsuleParallelAssignment(t *testing.T) {
	data := skillCapsuleMutate(t, func(m map[string]any) {
		r := skillCapsuleRegionAt(m, 0)
		r["writes"] = append(r["writes"].([]any), map[string]any{"path": []any{"staged"}, "value": map[string]any{"state": []any{"selected"}}})
		// selected was null on entry: the extra write must see null, not new oak.
	})
	c, e := CompileSkillCapsule(data)
	if e != nil {
		t.Fatal(e)
	}
	if r := skillCapsuleReplay(t, c, []byte(`{"item":"birch"}`), skillCapsuleInitial); r.Status != "completed" {
		t.Fatal(r)
	}
}

// ExampleCompileSkillCapsule demonstrates an offline trial. The source digest
// and successful recording must come from the caller's own retained archive.
func ExampleCompileSkillCapsule() {
	capsule, err := CompileSkillCapsule([]byte(skillCapsuleFixture))
	if err != nil {
		panic(err)
	}
	result, err := capsule.Replay([]byte(`{"item":"birch"}`), []byte(`{"available":"birch","selected":null,"staged":null,"ready":true}`))
	if err != nil {
		panic(err)
	}
	fmt.Println(result.Status, result.State["staged"], len(result.Actions), result.Residual == nil)
	// Output: completed birch 2 true
}

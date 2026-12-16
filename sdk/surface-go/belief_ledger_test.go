package surface

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"reflect"
	"strings"
	"testing"
)

func beliefClaim(id, value string, at uint64) BeliefObservation {
	return BeliefObservation{ID: id, Entity: "device:7", Predicate: "location", Value: value, Source: "sensor:" + id, ObservedAt: at}
}
func beliefVerified(id string) BeliefObservation {
	c := beliefClaim(id, "kitchen", 1)
	c.Verified = &BeliefVerification{"location-v1", "true"}
	return c
}
func beliefResult(id, value string) BeliefCashOut { return BeliefCashOut{id, "location-v1", value} }
func beliefEdge(from, to string, r BeliefRelation, at uint64) BeliefEdge {
	return BeliefEdge{from, to, r, at}
}
func beliefAdd(t *testing.T, l *BeliefLedger, b BeliefBatch) {
	t.Helper()
	if err := l.Append(b); err != nil {
		t.Fatal(err)
	}
}
func beliefBytes(t *testing.T, l BeliefLedger) []byte {
	t.Helper()
	b, err := l.Snapshot()
	if err != nil {
		t.Fatal(err)
	}
	return b
}
func beliefRefuse(t *testing.T, l *BeliefLedger, b BeliefBatch, kind BeliefErrorKind) {
	t.Helper()
	before := beliefBytes(t, *l)
	observations := l.Observations()
	edges := l.Edges()
	err := l.Append(b)
	var be *BeliefError
	if !errors.As(err, &be) || be.Kind != kind {
		t.Fatalf("want %s, got %v", kind, err)
	}
	if !bytes.Equal(before, beliefBytes(t, *l)) || !reflect.DeepEqual(observations, l.Observations()) || !reflect.DeepEqual(edges, l.Edges()) {
		t.Fatal("refusal mutated ledger")
	}
}
func beliefWant(t *testing.T, l BeliefLedger, at uint64, abstain BeliefAbstention, ids ...string) {
	t.Helper()
	r := l.Resolve("device:7", "location", at)
	if r.Abstain != abstain {
		t.Fatalf("at %d: %+v", at, r)
	}
	got := r.Candidates
	if abstain == "" {
		for _, c := range r.Observations {
			got = append(got, c.ID)
		}
	}
	if !reflect.DeepEqual(got, ids) {
		t.Fatalf("at %d: want %v got %v", at, ids, got)
	}
}

func TestBeliefLedgerPreserveResolveAndAbstain(t *testing.T) {
	var l BeliefLedger
	beliefAdd(t, &l, BeliefBatch{Observations: []BeliefObservation{beliefClaim("b", "hall", 20), beliefClaim("a", "kitchen", 10)}, Edges: []BeliefEdge{beliefEdge("a", "b", BeliefConflicts, 20)}})
	beliefWant(t, l, 9, BeliefNoEvidence)
	beliefWant(t, l, 10, "", "a")
	beliefWant(t, l, 20, BeliefConflict, "a", "b") // no newest-timestamp winner
	beliefAdd(t, &l, BeliefBatch{Edges: []BeliefEdge{beliefEdge("b", "a", BeliefSupersedes, 30)}})
	beliefWant(t, l, 29, BeliefConflict, "a", "b")
	beliefWant(t, l, 30, "", "b")
	if l.Observations()[1].Source != "sensor:a" || l.Observations()[0].ObservedAt != 20 {
		t.Fatal("lost attribution")
	}
	beliefAdd(t, &l, BeliefBatch{Observations: []BeliefObservation{beliefClaim("c", "hall", 40)}, Edges: []BeliefEdge{beliefEdge("c", "b", BeliefRefutes, 40)}})
	beliefWant(t, l, 40, "", "c") // retiring b never resurrects a
	if len(l.Observations()) != 3 || len(l.Edges()) != 3 {
		t.Fatal("lost history")
	}
	if l.Resolve("", "location", 100).Abstain != BeliefIdentityRequired {
		t.Fatal("identity required")
	}
	for _, entity := range []string{"device", "Device:7", "device:7 "} {
		if l.Resolve(entity, "location", 100).Abstain != BeliefNoEvidence {
			t.Fatal("guessed identity")
		}
	}
	var exact BeliefLedger
	for i, entity := range []string{"é", "e\u0301", "设备:7"} {
		c := beliefClaim(fmt.Sprint(i), entity, 0)
		c.Entity = entity
		beliefAdd(t, &exact, BeliefBatch{Observations: []BeliefObservation{c}})
	}
	for _, entity := range []string{"é", "e\u0301", "设备:7"} {
		r := exact.Resolve(entity, "location", 0)
		if len(r.Observations) != 1 || r.Observations[0].Value != entity {
			t.Fatal("UTF-8 identity folded")
		}
	}
	var agree BeliefLedger
	b := BeliefBatch{Observations: []BeliefObservation{beliefVerified("b"), beliefVerified("a")}, CashOut: []BeliefCashOut{beliefResult("a", "true"), beliefResult("b", "true")}}
	beliefAdd(t, &agree, b)
	before := beliefBytes(t, agree)
	b.Observations[0].Verified.Expected = "alias"
	b.Observations[1].Value = "alias"
	b.CashOut[0].Result = "alias"
	out := agree.Observations()
	out[0].Verified.Check = "alias"
	out[0].Value = "alias"
	r := agree.Resolve("device:7", "location", 1)
	r.Observations[0].Verified.Expected = "alias"
	if !bytes.Equal(before, beliefBytes(t, agree)) {
		t.Fatal("mutable alias")
	}
	beliefWant(t, agree, 1, "", "a", "b")
	copy := agree
	beliefAdd(t, &copy, BeliefBatch{Edges: []BeliefEdge{beliefEdge("b", "a", BeliefConflicts, 2)}, CashOut: []BeliefCashOut{beliefResult("a", "true"), beliefResult("b", "true")}})
	beliefWant(t, agree, 2, "", "a", "b")
	beliefWant(t, copy, 2, BeliefConflict, "a", "b")
	edges := copy.Edges()
	edges[0].To = "alias"
	beliefWant(t, copy, 2, BeliefConflict, "a", "b")
	// Backdated declarations change logical history, not append-time knowledge.
	beliefAdd(t, &l, BeliefBatch{Edges: []BeliefEdge{beliefEdge("b", "a", BeliefRefutes, 20)}})
	beliefWant(t, l, 20, "", "b")
}

func TestBeliefLedgerAtomicCashOutAndGraphRefusals(t *testing.T) {
	for _, relation := range []BeliefRelation{BeliefSupersedes, BeliefRefutes} {
		var l BeliefLedger
		beliefRefuse(t, &l, BeliefBatch{Observations: []BeliefObservation{beliefVerified("a")}}, BeliefCashOutRequired)
		beliefAdd(t, &l, BeliefBatch{Observations: []BeliefObservation{beliefVerified("a")}, CashOut: []BeliefCashOut{beliefResult("a", "true")}})
		b := BeliefBatch{Observations: []BeliefObservation{beliefClaim("b", "hall", 2)}}
		beliefRefuse(t, &l, b, BeliefCashOutRequired)
		b.CashOut = []BeliefCashOut{beliefResult("a", "false")}
		beliefRefuse(t, &l, b, BeliefCashOutFailed)
		b.Edges = []BeliefEdge{beliefEdge("b", "a", BeliefConflicts, 2)}
		beliefRefuse(t, &l, b, BeliefCashOutFailed)
		b.Edges = []BeliefEdge{beliefEdge("b", "a", relation, 100)}
		beliefAdd(t, &l, b) // future explicit retirement waives old obligation; failed optional evidence retained
		beliefWant(t, l, 2, BeliefConflict, "a", "b")
		beliefWant(t, l, 100, "", "b")
		beliefAdd(t, &l, BeliefBatch{Observations: []BeliefObservation{beliefClaim("c", "hall", 3)}})
		re, err := ReloadBeliefLedger(beliefBytes(t, l))
		if err != nil || !bytes.Equal(beliefBytes(t, re), beliefBytes(t, l)) {
			t.Fatal(err)
		}
	}
	for _, results := range [][]BeliefCashOut{
		{beliefResult("a", "true"), beliefResult("a", "true")},
		{beliefResult("unknown", "true")}, {{"a", "wrong", "true"}},
		{beliefResult("a", "")},
	} {
		var l BeliefLedger
		kind := BeliefInvalid
		if len(results) == 2 {
			kind = BeliefDuplicate
		}
		beliefRefuse(t, &l, BeliefBatch{Observations: []BeliefObservation{beliefVerified("a")}, CashOut: results}, kind)
	}
	var l BeliefLedger
	b := BeliefBatch{Observations: []BeliefObservation{beliefVerified("a"), beliefClaim("b", "x", 2)}, Edges: []BeliefEdge{beliefEdge("b", "a", BeliefRefutes, 2)}}
	beliefRefuse(t, &l, b, BeliefCashOutRequired) // even new immediately-retired verified claims
	b.CashOut = []BeliefCashOut{beliefResult("a", "false")}
	beliefRefuse(t, &l, b, BeliefCashOutFailed)
	b.CashOut = []BeliefCashOut{beliefResult("a", "true")}
	beliefAdd(t, &l, b)
	beliefRefuse(t, &l, BeliefBatch{Observations: []BeliefObservation{beliefClaim("c", "x", 2)}, CashOut: []BeliefCashOut{beliefResult("c", "true")}}, BeliefInvalid)
	var graph BeliefLedger
	beliefAdd(t, &graph, BeliefBatch{Observations: []BeliefObservation{beliefClaim("a", "x", 1), beliefClaim("b", "y", 2), beliefClaim("c", "z", 3)}})
	beliefRefuse(t, &graph, BeliefBatch{Observations: []BeliefObservation{beliefClaim("a", "new", 4)}}, BeliefDuplicate)
	cases := []struct {
		edges []BeliefEdge
		kind  BeliefErrorKind
	}{
		{[]BeliefEdge{beliefEdge("a", "missing", BeliefConflicts, 3)}, BeliefMissingEndpoint},
		{[]BeliefEdge{beliefEdge("a", "a", BeliefRefutes, 3)}, BeliefInvalid},
		{[]BeliefEdge{beliefEdge("b", "a", BeliefSupersedes, 1)}, BeliefInvalid},
		{[]BeliefEdge{beliefEdge("a", "b", "unknown", 3)}, BeliefInvalid},
		{[]BeliefEdge{beliefEdge("a", "b", BeliefConflicts, 3), beliefEdge("b", "a", BeliefConflicts, 4)}, BeliefDuplicate},
		{[]BeliefEdge{beliefEdge("a", "b", BeliefSupersedes, 3), beliefEdge("b", "c", BeliefRefutes, 3), beliefEdge("c", "a", BeliefSupersedes, 3)}, BeliefCycle},
	}
	for _, c := range cases {
		beliefRefuse(t, &graph, BeliefBatch{Edges: c.edges}, c.kind)
	}
	for _, field := range []string{"entity", "predicate"} {
		c := beliefClaim("d", "x", 1)
		if field == "entity" {
			c.Entity = "other"
		} else {
			c.Predicate = "other"
		}
		beliefRefuse(t, &graph, BeliefBatch{Observations: []BeliefObservation{c}, Edges: []BeliefEdge{beliefEdge("d", "a", BeliefRefutes, 3)}}, BeliefInvalid)
	}
	beliefAdd(t, &graph, BeliefBatch{Edges: []BeliefEdge{beliefEdge("b", "a", BeliefSupersedes, 3)}})
	beliefRefuse(t, &graph, BeliefBatch{Edges: []BeliefEdge{beliefEdge("b", "a", BeliefSupersedes, 4)}}, BeliefDuplicate)
	beliefRefuse(t, &graph, BeliefBatch{}, BeliefInvalid)
}

func TestBeliefLedgerDensityBoundsAndSnapshotReplay(t *testing.T) {
	var l BeliefLedger
	if d := l.ContradictionDensity(0); d != (BeliefDensity{}) || d.Per100() != 0 {
		t.Fatal(d)
	}
	other := beliefClaim("d", "other", 0)
	other.Entity = "unrelated"
	beliefAdd(t, &l, BeliefBatch{Observations: []BeliefObservation{beliefClaim("a", "x", 1), beliefClaim("b", "y", 1), beliefClaim("c", "z", 1), other}, Edges: []BeliefEdge{beliefEdge("a", "b", BeliefConflicts, 1)}})
	for _, v := range []struct {
		at uint64
		d  BeliefDensity
	}{{0, BeliefDensity{0, 1}}, {1, BeliefDensity{3, 4}}} {
		if d := l.ContradictionDensity(v.at); d != v.d {
			t.Fatalf("Rust vector: %+v", d)
		}
	}
	if l.ContradictionDensity(1).Per100() != 75 {
		t.Fatal("percentage")
	}
	beliefAdd(t, &l, BeliefBatch{Edges: []BeliefEdge{beliefEdge("c", "a", BeliefSupersedes, 2), beliefEdge("c", "b", BeliefRefutes, 2)}})
	if l.ContradictionDensity(2) != (BeliefDensity{0, 2}) {
		t.Fatal("retirement density")
	}
	raw := beliefBytes(t, l)
	re, err := ReloadBeliefLedger(raw)
	if err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(raw, beliefBytes(t, re)) {
		t.Fatal("nondeterministic replay")
	}
	for _, at := range []uint64{0, 1, 2, ^uint64(0)} {
		if !reflect.DeepEqual(l.Resolve("device:7", "location", at), re.Resolve("device:7", "location", at)) || l.ContradictionDensity(at) != re.ContradictionDensity(at) {
			t.Fatal("replay reads")
		}
	}
	for _, bad := range [][]byte{[]byte(`{}`), []byte(`{"version":2,"batches":[]}`), []byte(`{"version":1,"batches":[],"extra":0}`), []byte(`{"version":1,"version":1,"batches":[]}`), []byte(`{"Version":1,"batches":[]}`), []byte(`{"version":1,"batches":null}`), append(append([]byte{}, raw...), '0'), raw[:len(raw)-1]} {
		if _, err := ReloadBeliefLedger(bad); err == nil {
			t.Fatalf("accepted corrupt %s", bad)
		}
	}
	var doc map[string]any
	json.Unmarshal(raw, &doc)
	doc["batches"].([]any)[1].(map[string]any)["edges"].([]any)[0].(map[string]any)["to"] = "missing"
	corrupt, _ := json.Marshal(doc)
	if _, err := ReloadBeliefLedger(corrupt); err == nil {
		t.Fatal("trusted graph")
	}
	var verified BeliefLedger
	beliefAdd(t, &verified, BeliefBatch{Observations: []BeliefObservation{beliefVerified("a")}, CashOut: []BeliefCashOut{beliefResult("a", "true")}})
	corrupt = bytes.Replace(beliefBytes(t, verified), []byte(`"result":"true"`), []byte(`"result":"false"`), 1)
	if _, err := ReloadBeliefLedger(corrupt); err == nil {
		t.Fatal("trusted verification history")
	}
	t.Run("inclusive text bytes", func(t *testing.T) {
		for field := 0; field < 7; field++ {
			var l BeliefLedger
			c := beliefVerified("a")
			limit := BeliefMaxIDBytes
			set := func(s string) {
				switch field {
				case 0:
					c.ID = s
				case 1:
					c.Entity = s
				case 2:
					c.Predicate = s
				case 3:
					c.Source = s
				case 4:
					c.Value = s
				case 5:
					c.Verified.Check = s
				case 6:
					c.Verified.Expected = s
				}
			}
			if field == 4 {
				limit = BeliefMaxPayloadBytes
			}
			if field == 6 {
				limit = BeliefMaxResultBytes
			}
			// Multibyte input counts bytes, not runes; strings can include NUL.
			value := strings.Repeat("é", limit/2)
			set(value)
			b := BeliefBatch{Observations: []BeliefObservation{c}, CashOut: []BeliefCashOut{{c.ID, c.Verified.Check, c.Verified.Expected}}}
			beliefAdd(t, &l, b)
			set(value + "x")
			b.Observations = []BeliefObservation{c}
			b.CashOut = []BeliefCashOut{{c.ID, c.Verified.Check, c.Verified.Expected}}
			var empty BeliefLedger
			beliefRefuse(t, &empty, b, BeliefInvalid)
			set("")
			b.Observations = []BeliefObservation{c}
			beliefRefuse(t, &empty, b, BeliefInvalid)
			set(string([]byte{255}))
			b.Observations = []BeliefObservation{c}
			beliefRefuse(t, &empty, b, BeliefInvalid)
		}
		var l BeliefLedger
		c := beliefVerified("a")
		c.Verified.Expected = strings.Repeat("\x00", BeliefMaxResultBytes)
		beliefAdd(t, &l, BeliefBatch{Observations: []BeliefObservation{c}, CashOut: []BeliefCashOut{{"a", c.Verified.Check, c.Verified.Expected}}})
		if _, err := ReloadBeliefLedger(beliefBytes(t, l)); err != nil {
			t.Fatal("escaped result", err)
		}
		c = beliefClaim("b", strings.Repeat("\x00", BeliefMaxPayloadBytes), 1)
		beliefAdd(t, &l, BeliefBatch{Observations: []BeliefObservation{c}, CashOut: []BeliefCashOut{{"a", "location-v1", strings.Repeat("\x00", BeliefMaxResultBytes)}}})
		if _, err := ReloadBeliefLedger(beliefBytes(t, l)); err != nil {
			t.Fatal("escaped payload", err)
		}
	})
	t.Run("snapshot Unicode", func(t *testing.T) {
		var l BeliefLedger
		beliefAdd(t, &l, BeliefBatch{Observations: []BeliefObservation{beliefClaim("a", "marker", 1)}})
		for _, tc := range []struct {
			name, raw string
			valid     bool
		}{
			{"invalid UTF-8", "\xff", false},
			{"high surrogate", `\ud800`, false},
			{"low surrogate", `\udc00`, false},
			{"wrong pair", `\ud800\u0041`, false},
			{"valid pair", `\ud83d\ude00`, true},
			{"escaped backslash", `\\ud800`, true},
			{"replacement rune", "\ufffd", true},
		} {
			t.Run(tc.name, func(t *testing.T) {
				data := bytes.Replace(beliefBytes(t, l), []byte("marker"), []byte(tc.raw), 1)
				reloaded, err := ReloadBeliefLedger(data)
				if (err == nil) != tc.valid {
					t.Fatalf("valid=%v: %v", tc.valid, err)
				}
				if !tc.valid && len(reloaded.batches) != 0 {
					t.Fatal("partial ledger returned")
				}
			})
		}
	})
	t.Run("record and edge counts", func(t *testing.T) {
		var l BeliefLedger
		b := BeliefBatch{}
		for i := 0; i < BeliefMaxRecords; i++ {
			b.Observations = append(b.Observations, beliefClaim(fmt.Sprint(i), "x", 1))
		}
		beliefAdd(t, &l, b)
		beliefRefuse(t, &l, BeliefBatch{Observations: []BeliefObservation{beliefClaim("overflow", "x", 1)}}, BeliefLimit)
		edges := []BeliefEdge{}
		for i := 0; i < 33; i++ {
			for j := i + 1; j < 33; j++ {
				edges = append(edges, beliefEdge(fmt.Sprint(i), fmt.Sprint(j), BeliefConflicts, 1))
			}
		}
		beliefAdd(t, &l, BeliefBatch{Edges: edges[:BeliefMaxEdges]})
		beliefRefuse(t, &l, BeliefBatch{Edges: edges[BeliefMaxEdges : BeliefMaxEdges+1]}, BeliefLimit)
	})
	t.Run("result history count", func(t *testing.T) {
		var l BeliefLedger
		initial := BeliefBatch{}
		for i := 0; i < 64; i++ {
			id := fmt.Sprint(i)
			initial.Observations = append(initial.Observations, beliefVerified(id))
			initial.CashOut = append(initial.CashOut, beliefResult(id, "true"))
		}
		beliefAdd(t, &l, initial)
		for i := 1; i < 64; i++ {
			beliefAdd(t, &l, BeliefBatch{Observations: []BeliefObservation{beliefClaim(fmt.Sprintf("extra:%d", i), "x", 1)}, CashOut: initial.CashOut})
		}
		if l.results != BeliefMaxResults {
			t.Fatal(l.results)
		}
		beliefRefuse(t, &l, BeliefBatch{Observations: []BeliefObservation{beliefClaim("overflow", "x", 1)}, CashOut: initial.CashOut}, BeliefLimit)
		if _, err := ReloadBeliefLedger(beliefBytes(t, l)); err != nil {
			t.Fatal(err)
		}
	})
	t.Run("snapshot bytes", func(t *testing.T) {
		var l BeliefLedger
		b := BeliefBatch{}
		for i := 0; i < BeliefMaxRecords; i++ {
			b.Observations = append(b.Observations, beliefClaim(fmt.Sprint(i), strings.Repeat("x", BeliefMaxPayloadBytes), 1))
		}
		beliefRefuse(t, &l, b, BeliefLimit)
		empty := beliefBytes(t, l)
		padded := append(empty, bytes.Repeat([]byte{' '}, BeliefMaxSnapshotBytes-len(empty))...)
		if _, err := ReloadBeliefLedger(padded); err != nil {
			t.Fatal("inclusive snapshot bound", err)
		}
		if _, err := ReloadBeliefLedger(append(padded, ' ')); err == nil {
			t.Fatal("snapshot overflow")
		}
	})
}

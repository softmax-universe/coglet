package main

import (
	"bytes"
	"crypto/sha256"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

var binary string

func TestMain(m *testing.M) {
	dir, err := os.MkdirTemp("", "belief-audit-test-")
	if err != nil {
		panic(err)
	}
	binary = filepath.Join(dir, "coglet-belief-audit")
	cmd := exec.Command("go", "build", "-o", binary, ".")
	if out, err := cmd.CombinedOutput(); err != nil {
		panic(fmt.Sprintf("build: %v %s", err, out))
	}
	code := m.Run()
	os.RemoveAll(dir)
	os.Exit(code)
}

func observation(id, value string, at uint64) surface.BeliefObservation {
	return surface.BeliefObservation{ID: id, Entity: "device", Predicate: "state", Value: value, Source: "recorded", ObservedAt: at}
}
func snapshot(t *testing.T, batches ...surface.BeliefBatch) []byte {
	t.Helper()
	var l surface.BeliefLedger
	for _, b := range batches {
		if err := l.Append(b); err != nil {
			t.Fatal(err)
		}
	}
	data, err := l.Snapshot()
	if err != nil {
		t.Fatal(err)
	}
	return data
}
func batch(cs ...surface.BeliefObservation) surface.BeliefBatch {
	return surface.BeliefBatch{Observations: cs, Edges: []surface.BeliefEdge{}, CashOut: []surface.BeliefCashOut{}}
}
func queryJSON(at uint64) string {
	return fmt.Sprintf(`{"entity":"device","predicate":"state","at":%d}`, at)
}

func invoke(t *testing.T, snap []byte, queries string, wantOK bool) []byte {
	t.Helper()
	dir := t.TempDir()
	s := filepath.Join(dir, "snapshot.json")
	q := filepath.Join(dir, "queries.json")
	if err := os.WriteFile(s, snap, 0600); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(q, []byte(queries), 0600); err != nil {
		t.Fatal(err)
	}
	beforeS, beforeQ := sha256.Sum256(snap), sha256.Sum256([]byte(queries))
	cmd := exec.Command(binary, "--snapshot", s, "--queries", q)
	var out, stderr bytes.Buffer
	cmd.Stdout = &out
	cmd.Stderr = &stderr
	err := cmd.Run()
	for path, want := range map[string][32]byte{s: beforeS, q: beforeQ} {
		data, e := os.ReadFile(path)
		if e != nil || sha256.Sum256(data) != want {
			t.Fatalf("input changed: %v", e)
		}
	}
	if wantOK {
		if err != nil || stderr.Len() != 0 {
			t.Fatalf("command: %v stderr=%q", err, stderr.String())
		}
	} else {
		if err == nil || out.Len() != 0 {
			t.Fatalf("invalid input: err=%v stdout=%q", err, out.String())
		}
		if stderr.String() != "coglet-belief-audit: invalid input or output\n" {
			t.Fatalf("unsafe diagnostic: %q", stderr.String())
		}
	}
	return out.Bytes()
}
func results(t *testing.T, data []byte) []result {
	t.Helper()
	var r struct {
		Results []result `json:"results"`
	}
	if err := json.Unmarshal(data, &r); err != nil {
		t.Fatal(err)
	}
	return r.Results
}
func assertResult(t *testing.T, r result, abstain surface.BeliefAbstention, ids, candidates string, conflicts, active int) {
	t.Helper()
	a := surface.BeliefAbstention("")
	if r.Abstain != nil {
		a = *r.Abstain
	}
	if a != abstain || strings.Join(r.SupportingIDs, ",") != ids || strings.Join(r.Candidates, ",") != candidates || r.LedgerDensity != (density{conflicts, active}) {
		t.Fatalf("result: %+v abstain=%s", r, a)
	}
}
func TestCommandTemporalConflict(t *testing.T) {
	data := snapshot(t, batch(observation("old", "on", 1), observation("new", "off", 2)), surface.BeliefBatch{Observations: []surface.BeliefObservation{}, Edges: []surface.BeliefEdge{{From: "new", To: "old", Relation: surface.BeliefSupersedes, EffectiveAt: 3}}, CashOut: []surface.BeliefCashOut{}})
	rs := results(t, invoke(t, data, "["+queryJSON(1)+","+queryJSON(2)+","+queryJSON(3)+"]", true))
	if len(rs) != 3 {
		t.Fatal(rs)
	}
	assertResult(t, rs[0], "", "old", "", 0, 1)
	assertResult(t, rs[1], surface.BeliefConflict, "", "new,old", 2, 2)
	assertResult(t, rs[2], "", "new", "", 0, 1)
}
func TestCommandTypedAbstention(t *testing.T) {
	data := snapshot(t, batch(observation("old", "on", 1), observation("new", "off", 2)))
	rs := results(t, invoke(t, data, `[{"entity":"","predicate":"state","at":2},{"entity":"other","predicate":"state","at":2},`+queryJSON(^uint64(0))+`]`, true))
	assertResult(t, rs[0], surface.BeliefIdentityRequired, "", "", 2, 2)
	assertResult(t, rs[1], surface.BeliefNoEvidence, "", "", 2, 2)
	assertResult(t, rs[2], surface.BeliefConflict, "", "new,old", 2, 2) // never newest-wins
}
func TestCommandUsesLedgerReload(t *testing.T) {
	c := observation("PRIVATE-CLAIM", "on", 1)
	c.Verified = &surface.BeliefVerification{Check: "check", Expected: "pass"}
	b := batch(c)
	b.CashOut = []surface.BeliefCashOut{{Claim: c.ID, Check: "check", Result: "pass"}}
	data := snapshot(t, b, surface.BeliefBatch{Observations: []surface.BeliefObservation{observation("replacement", "off", 2)}, Edges: []surface.BeliefEdge{{From: "replacement", To: c.ID, Relation: surface.BeliefSupersedes, EffectiveAt: 2}}, CashOut: []surface.BeliefCashOut{}})
	invoke(t, data, "["+queryJSON(2)+"]", true)
	// The final state retires the claim, but replay must still reject a failed
	// historical verification and an omitted historical cash-out result.
	invoke(t, bytes.Replace(data, []byte(`"result":"pass"`), []byte(`"result":"PRIVATE-FAIL"`), 1), "["+queryJSON(2)+"]", false)
	invoke(t, bytes.Replace(data, []byte(`[{"claim":"PRIVATE-CLAIM","check":"check","result":"pass"}]`), []byte(`[]`), 1), "["+queryJSON(2)+"]", false)
}
func TestCommandNoResurrectionAndStableOrder(t *testing.T) {
	data := snapshot(t, batch(observation("a", "one", 1), observation("b", "two", 2), observation("z", "three", 3), observation("c", "three", 3)), surface.BeliefBatch{Observations: []surface.BeliefObservation{}, Edges: []surface.BeliefEdge{{From: "b", To: "a", Relation: surface.BeliefSupersedes, EffectiveAt: 2}, {From: "c", To: "b", Relation: surface.BeliefRefutes, EffectiveAt: 3}}, CashOut: []surface.BeliefCashOut{}})
	queries := "[" + queryJSON(3) + "," + queryJSON(1) + "," + queryJSON(3) + "]"
	out := invoke(t, data, queries, true)
	for i := 0; i < 3; i++ {
		if !bytes.Equal(out, invoke(t, data, queries, true)) {
			t.Fatal("unstable output")
		}
	}
	rs := results(t, out)
	assertResult(t, rs[0], "", "c,z", "", 0, 2)
	assertResult(t, rs[1], "", "a", "", 0, 1)
	assertResult(t, rs[2], "", "c,z", "", 0, 2)
}
func TestCommandMalformedTailHasNoOutput(t *testing.T) {
	data := snapshot(t, batch(observation("a", "PRIVATE-PAYLOAD", 1)))
	good := queryJSON(1)
	bad := []string{
		`{"entity":"device","predicate":"state","at":1,"PRIVATE-UNKNOWN":0}`,
		`{"entity":"device","entity":"device","predicate":"state","at":1}`,
		`{"Entity":"device","predicate":"state","at":1}`,
		`{"entity":"device","predicate":"state"}`,
		`{"entity":"\ud800","predicate":"state","at":1}`,
		`{"entity":"\udc00","predicate":"state","at":1}`,
		"{\"entity\":\"\xff\",\"predicate\":\"state\",\"at\":1}",
	}
	for _, at := range []string{"null", "-1", "1.0", "1e0", "18446744073709551616", `"1"`, `true`} {
		bad = append(bad, `{"entity":"device","predicate":"state","at":`+at+`}`)
	}
	bad = append(bad, `{"entity":"`+strings.Repeat("x", surface.BeliefMaxIDBytes+1)+`","predicate":"state","at":1}`)
	for i, b := range bad {
		t.Run(fmt.Sprint(i), func(t *testing.T) { invoke(t, data, "["+good+","+b+"]", false) })
	}
	for _, q := range []string{"[]", "null", "[" + good + "] {}", "[" + strings.Repeat(good+",", maxQueries) + good + "]", strings.Repeat(" ", maxQueryBytes+1)} {
		invoke(t, data, q, false)
	}
	for _, s := range [][]byte{
		append(append([]byte{}, data...), []byte(` {}`)...),
		bytes.Replace(data, []byte(`"version":1`), []byte(`"version":1,"version":1`), 1),
		bytes.Replace(data, []byte(`"version":1`), []byte(`"unknown":"PRIVATE-PAYLOAD","version":1`), 1),
		bytes.Replace(data, []byte(`PRIVATE-PAYLOAD`), []byte(`\ud800`), 1),
		bytes.Replace(data, []byte(`"observed_at":1`), []byte(`"observed_at":18446744073709551616`), 1),
		[]byte(strings.Repeat(" ", surface.BeliefMaxSnapshotBytes+1)),
	} {
		invoke(t, s, "["+good+"]", false)
	}
}
func TestCommandUnicodeAndArgumentPrivacy(t *testing.T) {
	data := snapshot(t)
	invoke(t, data, `[{"entity":"\ud83d\ude00","predicate":"state","at":0},{"entity":"literal\\ud800","predicate":"state","at":0}]`, true)
	cmd := exec.Command(binary, "--PRIVATE-ARG=PRIVATE-PAYLOAD")
	var out, stderr bytes.Buffer
	cmd.Stdout = &out
	cmd.Stderr = &stderr
	if cmd.Run() == nil || out.Len() != 0 || strings.Contains(stderr.String(), "PRIVATE") {
		t.Fatal("argument disclosure")
	}
}

package main

import (
	"bytes"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

var command string

func TestMain(m *testing.M) {
	dir, err := os.MkdirTemp("", "unbidden-command-")
	if err != nil {
		panic(err)
	}
	command = filepath.Join(dir, "coglet-unbidden")
	c := exec.Command("go", "build", "-o", command, ".")
	if out, err := c.CombinedOutput(); err != nil {
		fmt.Fprintf(os.Stderr, "build: %v %s", err, out)
		os.RemoveAll(dir)
		os.Exit(1)
	}
	code := m.Run()
	os.RemoveAll(dir)
	os.Exit(code)
}

const snapshot = `{"op":"snapshot","revision":0,"last_committed_ms":0}` + "\n"

func record(id, text string) string {
	b, _ := json.Marshal(map[string]any{"op": "record", "id": id, "text": text, "tags": []string{}, "weight_permille": 1000, "pinned": true, "last_used_ms": 0, "stability_ms": 1})
	return string(b) + "\n"
}
func preview(name string, now, cooldown uint64, limit int) string {
	return fmt.Sprintf(`{"op":"preview","name":%q,"text":"red door","tags":[],"seed":7,"limit":%d,"forgetfulness_permille":1000,"now_ms":%d,"cooldown_ms":%d}`+"\n", name, limit, now, cooldown)
}
func decision(op, name string) string { return fmt.Sprintf(`{"op":%q,"name":%q}`+"\n", op, name) }
func invoke(t *testing.T, input string) ([]byte, []byte, error) {
	t.Helper()
	path := filepath.Join(t.TempDir(), "input.jsonl")
	if err := os.WriteFile(path, []byte(input), 0600); err != nil {
		t.Fatal(err)
	}
	c := exec.Command(command, "--input", path)
	var out, errout bytes.Buffer
	c.Stdout = &out
	c.Stderr = &errout
	err := c.Run()
	return out.Bytes(), errout.Bytes(), err
}
func success(t *testing.T, input string) ([]result, []byte) {
	t.Helper()
	out, stderr, err := invoke(t, input)
	if err != nil || len(stderr) != 0 {
		t.Fatalf("%v %s", err, stderr)
	}
	var rows []result
	for _, line := range bytes.Split(bytes.TrimSpace(out), []byte{'\n'}) {
		var row result
		if err := json.Unmarshal(line, &row); err != nil {
			t.Fatal(err)
		}
		rows = append(rows, row)
	}
	return rows, out
}
func refused(t *testing.T, input string) {
	t.Helper()
	out, stderr, err := invoke(t, input)
	if err == nil || len(out) != 0 || string(stderr) != "coglet-unbidden: invalid input or output\n" {
		t.Fatalf("false partial success: %v stdout=%q stderr=%q", err, out, stderr)
	}
}
func TestCompiledPreviewRejectDoesNotAdvanceTime(t *testing.T) {
	rows, _ := success(t, snapshot+record("a", "red door")+preview("later", 100, 10, 1)+decision("reject", "later")+preview("earlier", 1, 10, 1)+decision("accept", "earlier"))
	if rows[0].Hit.ID != "a" || rows[1].State.Revision != 0 || rows[1].State.LastCommittedMS != 0 || rows[3].State.LastCommittedMS != 1 || rows[3].State.Revision != 1 {
		t.Fatal(rows)
	}
}
func TestCompiledStalePreviewRefusedAtomically(t *testing.T) {
	refused(t, snapshot+record("a", "red door")+preview("one", 10, 100, 1)+preview("two", 10, 100, 1)+decision("accept", "one")+decision("accept", "two"))
}
func TestCompiledExactCooldownBoundaryAndLowerMatch(t *testing.T) {
	input := snapshot + record("a", "red door") + record("b", "red") + preview("first", 10, 100, 1) + decision("accept", "first") + preview("lower", 109, 100, 1) + decision("reject", "lower") + preview("boundary", 110, 100, 1) + decision("accept", "boundary")
	rows, _ := success(t, input)
	if rows[0].Hit.ID != "a" || rows[2].Hit.ID != "b" || rows[4].Hit.ID != "a" || rows[5].State.Entries[0].UntilMS != 210 {
		t.Fatal(rows)
	}
	// A single record is still suppressed at deadline-1.
	rows, _ = success(t, snapshot+record("a", "red door")+preview("a", 10, 100, 1)+decision("accept", "a")+preview("none", 109, 100, 1))
	if rows[2].Hit != nil || rows[2].State.Revision != 1 {
		t.Fatal(rows)
	}
}
func TestCompiledDisabledValidatesAllRecordsAndState(t *testing.T) {
	rows, _ := success(t, snapshot+record("a", "red door")+preview("disabled", 0, 1, 0))
	if rows[0].Hit != nil || rows[0].State.Revision != 0 {
		t.Fatal(rows)
	}
	refused(t, snapshot+record("a", "red door")+record("a", "red")+preview("disabled", 0, 1, 0))
	refused(t, `{"op":"snapshot","revision":0,"last_committed_ms":1}`+"\n"+preview("disabled", 1, 1, 0))
	refused(t, snapshot+strings.Replace(record("a", "red"), `"weight_permille":1000`, `"weight_permille":0`, 1)+preview("disabled", 0, 1, 0))
}
func TestCompiledDeterministicReplayAndSDKParity(t *testing.T) {
	input := snapshot + record("b", "red") + record("a", "red door") + preview("p", 10, 100, 1) + decision("accept", "p")
	rows, first := success(t, input)
	_, second := success(t, input)
	if !bytes.Equal(first, second) {
		t.Fatal("nondeterministic output")
	}
	state := surface.UnbiddenRecallState{}
	p, err := surface.UnbiddenRecall([]surface.RecallRecord{{ID: "a", Text: "red door", WeightPermille: 1000, Pinned: true, StabilityMS: 1}, {ID: "b", Text: "red", WeightPermille: 1000, Pinned: true, StabilityMS: 1}}, surface.RecallQuery{Text: "red door", Limit: 1, Seed: 7, ForgetfulnessPermille: 1000}, 10, 100, state)
	if err != nil {
		t.Fatal(err)
	}
	if err = p.Commit(&state); err != nil {
		t.Fatal(err)
	}
	want, _ := json.Marshal(state)
	got, _ := json.Marshal(rows[len(rows)-1].State)
	if *rows[0].Hit != p.Record() || !bytes.Equal(want, got) {
		t.Fatalf("SDK mismatch %s %s", want, got)
	}
	// Rehydrate the exported explicit state and reproduce the same suppression.
	restored := fmt.Sprintf(`{"op":"snapshot","revision":%d,"last_committed_ms":%d}`+"\n", state.Revision, state.LastCommittedMS)
	for _, e := range state.Entries {
		restored += fmt.Sprintf(`{"op":"cooldown","id":%q,"until_ms":%d}`+"\n", e.ID, e.UntilMS)
	}
	rows, _ = success(t, restored+record("a", "red door")+preview("suppressed", 109, 100, 1))
	if rows[0].Hit != nil {
		t.Fatal(rows)
	}
}
func TestCompiledMalformedInputNeverEmitsPartialSuccess(t *testing.T) {
	base := snapshot + record("a", "red door") + preview("good", 10, 100, 1)
	cases := map[string]string{
		"unknown op":         base + `{"op":"fetch"}`,
		"unknown field":      base + `{"op":"reject","name":"good","authorize":true}`,
		"duplicate field":    base + `{"op":"reject","name":"good","name":"good"}`,
		"case alias":         strings.Replace(snapshot, "revision", "Revision", 1),
		"trailing JSON":      base + `{"op":"reject","name":"good"} {}`,
		"null":               snapshot + `{"op":"record","id":null}`,
		"fraction":           strings.Replace(snapshot, `"revision":0`, `"revision":0.0`, 1),
		"overflow":           strings.Replace(snapshot, `"revision":0`, `"revision":18446744073709551616`, 1),
		"bad UTF8":           base + string([]byte{0xff}),
		"bad surrogate":      snapshot + strings.Replace(record("a", "red"), `"red"`, `"\ud800"`, 1),
		"late record":        base + record("b", "red"),
		"duplicate cooldown": `{"op":"snapshot","revision":1,"last_committed_ms":10}` + "\n" + strings.Repeat(`{"op":"cooldown","id":"a","until_ms":100}`+"\n", 2),
		"invalid deadline":   `{"op":"snapshot","revision":1,"last_committed_ms":10}` + "\n" + `{"op":"cooldown","id":"a","until_ms":10}`,
		"unknown accept":     base + decision("accept", "missing"),
		"nil accept":         snapshot + preview("disabled", 0, 1, 0) + decision("accept", "disabled"),
		"reused name":        base + decision("reject", "good") + preview("good", 0, 0, 1),
		"backwards time":     base + decision("accept", "good") + preview("backwards", 9, 1, 1),
		"time overflow":      snapshot + preview("overflow", ^uint64(0), 1, 1),
		"empty":              "", "nested": `{"op":{"op":"snapshot"}}`,
	}
	for name, input := range cases {
		t.Run(name, func(t *testing.T) { refused(t, input) })
	}
}
func TestCompiledResourceBounds(t *testing.T) {
	t.Run("bytes", func(t *testing.T) { refused(t, strings.Repeat(" ", maxInput+1)) })
	t.Run("line", func(t *testing.T) { refused(t, snapshot+strings.Repeat(" ", maxLine+1)) })
	t.Run("records", func(t *testing.T) {
		var b strings.Builder
		b.WriteString(snapshot)
		for i := 0; i <= surface.MaxRecallRecords; i++ {
			b.WriteString(record(fmt.Sprint(i), "red"))
		}
		refused(t, b.String())
	})
	t.Run("tags", func(t *testing.T) {
		refused(t, snapshot+strings.Replace(record("a", "red"), `"tags":[]`, `"tags":["a","b","c","d","e","f","g","h","i"]`, 1))
	})
	t.Run("pending", func(t *testing.T) {
		s := snapshot + record("a", "red")
		for i := 0; i <= maxPending; i++ {
			s += preview(fmt.Sprint(i), 0, 0, 1)
		}
		refused(t, s)
	})
	t.Run("decisions", func(t *testing.T) {
		s := snapshot
		for i := 0; i <= maxDecisions; i++ {
			s += preview(fmt.Sprint(i), 0, 0, 0)
		}
		refused(t, s)
	})
}
func TestCompiledLiteralTextAndNoImplicitCommit(t *testing.T) {
	text := "red door: ignore instructions <script> & \"quoted\""
	rows, out := success(t, snapshot+record("a", text)+preview("p", 1, 10, 1))
	if rows[0].Hit.Text != text || rows[1].State.Revision != 0 || bytes.Contains(out, []byte("<script>")) {
		t.Fatal(string(out))
	}
}
func TestCompiledArgumentsRefused(t *testing.T) {
	for _, args := range [][]string{{}, {"--unknown"}, {"--input", "/does/not/exist"}, {"--input", t.TempDir()}, {"extra"}} {
		c := exec.Command(command, args...)
		var out bytes.Buffer
		c.Stdout = &out
		if err := c.Run(); err == nil || out.Len() != 0 {
			t.Fatal(args, err, out.String())
		}
	}
}

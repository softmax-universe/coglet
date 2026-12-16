package main

import (
	"bytes"
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

var executable string

func TestMain(m *testing.M) {
	dir, err := os.MkdirTemp("", "coglet-compact-test-")
	if err != nil {
		panic(err)
	}
	executable = filepath.Join(dir, "coglet-compact")
	cmd := exec.Command("go", "build", "-o", executable, ".")
	if b, err := cmd.CombinedOutput(); err != nil {
		panic(string(b))
	}
	code := m.Run()
	os.RemoveAll(dir)
	os.Exit(code)
}

func fixture() request {
	return request{Initial: &initial{Prefix: "history\nKEEP\n", CutBytes: 8, NowMS: 10, ExpiresMS: 100, HardCeilingBPS: 9000, StableSystem: "RULES\n", InputByteLimit: 1024}, Operations: []operation{}}
}
func tail(now uint64, text string) operation {
	return operation{Type: "assemble", NowMS: now, Occupancy: &surface.PrefixOccupancy{Used: 1, Capacity: 10}, UserTail: &text}
}
func stage(now uint64) operation {
	return operation{Type: "stage", NowMS: now, Summary: &surface.PrefixSummary{Binding: surface.PrefixBinding{Generation: 0, Prefix: "history\nKEEP\n", CutBytes: 8}, Text: "short\n"}}
}
func encode(t *testing.T, r request) []byte {
	t.Helper()
	b, err := json.Marshal(r)
	if err != nil {
		t.Fatal(err)
	}
	return b
}
func invoke(t *testing.T, input []byte, ok bool, args ...string) []byte {
	t.Helper()
	cmd := exec.Command(executable, args...)
	cmd.Stdin = bytes.NewReader(input)
	var stdout, stderr bytes.Buffer
	cmd.Stdout, cmd.Stderr = &stdout, &stderr
	err := cmd.Run()
	if ok {
		if err != nil || stderr.Len() != 0 {
			t.Fatalf("execution: %v, %q", err, stderr.String())
		}
	} else {
		if err == nil || stdout.Len() != 0 || stderr.String() != "coglet-compact: refused request\n" {
			t.Fatalf("refusal: %v stdout=%d stderr=%q", err, stdout.Len(), stderr.String())
		}
	}
	return stdout.Bytes()
}
func run(t *testing.T, r request) response {
	t.Helper()
	b := invoke(t, encode(t, r), true)
	// All successful executions must be byte-for-byte repeatable.
	if again := invoke(t, encode(t, r), true); !bytes.Equal(b, again) {
		t.Fatal("nondeterministic output")
	}
	var out response
	if err := json.Unmarshal(b, &out); err != nil {
		t.Fatal(err)
	}
	return out
}

func TestExecutableWarmStageExpiryAndRestore(t *testing.T) {
	r := fixture()
	r.Operations = []operation{tail(11, "first"), stage(12), tail(99, "second"), tail(100, "third"), tail(100, "fourth")}
	out := run(t, r)
	want := []string{"preserved", "staged", "preserved", "activated", "needs_summary"}
	for i, status := range want {
		if out.Results[i].Status != status {
			t.Fatalf("status %d: %v", i, out.Results[i])
		}
	}
	if out.Results[0].GatewayInput["system"] != "history\nKEEP\nRULES\n" || out.Results[2].GatewayInput["system"] != out.Results[0].GatewayInput["system"] {
		t.Fatal("warm stable bytes changed")
	}
	if out.Results[2].GatewayInput["user"] != "second" || out.Results[3].GatewayInput["system"] != "short\nKEEP\nRULES\n" {
		t.Fatal("assembly bytes")
	}
	if out.Results[1].GatewayInput != nil || out.Results[4].GatewayInput != nil || out.Snapshot.Controller.Generation != 1 || out.Snapshot.Controller.Staged != nil {
		t.Fatal("activation/fallback")
	}
	restored := run(t, request{Snapshot: &out.Snapshot, Operations: []operation{tail(100, "again")}})
	r.Operations = append(r.Operations, tail(100, "again"))
	continuous := run(t, r)
	if !reflect.DeepEqual(restored.Snapshot, continuous.Snapshot) || !reflect.DeepEqual(restored.Results[0], continuous.Results[5]) {
		t.Fatal("restore differs")
	}
	// Staged work survives a JSON round-trip without activating at restore.
	r = fixture()
	r.Operations = []operation{stage(10)}
	staged := run(t, r)
	if staged.Snapshot.Controller.Prefix != r.Initial.Prefix || staged.Snapshot.Controller.Generation != 0 {
		t.Fatal("stage activated")
	}
	resumed := run(t, request{Snapshot: &staged.Snapshot, Operations: []operation{tail(100, "x")}})
	if resumed.Results[0].Status != "activated" {
		t.Fatal("staged restore")
	}
}

func TestExecutableInclusiveCeilingAndExplicitExpiry(t *testing.T) {
	r := fixture()
	at := tail(10, "x")
	at.Occupancy = &surface.PrefixOccupancy{Used: 9, Capacity: 10}
	below := tail(10, "x")
	below.Occupancy = &surface.PrefixOccupancy{Used: 8999, Capacity: 10000}
	expiry := uint64(200)
	r.Operations = []operation{stage(10), below, at, {Type: "set_expiry", NowMS: 10, ExpiresMS: &expiry}, tail(199, "x")}
	out := run(t, r)
	if out.Results[1].Status != "preserved" || out.Results[2].Status != "activated" || out.Results[4].Status != "preserved" || out.Snapshot.Controller.Generation != 1 {
		t.Fatal(out.Results)
	}
	// Full-width occupancy products must remain the SDK's overflow-safe decision.
	r = fixture()
	at.Occupancy = &surface.PrefixOccupancy{Used: ^uint64(0), Capacity: ^uint64(0)}
	r.Operations = []operation{stage(10), at}
	if run(t, r).Results[1].Status != "activated" {
		t.Fatal("full-width ceiling")
	}
}

func TestExecutableOperationRefusalIsWholeBatch(t *testing.T) {
	cases := map[string]func(*request){
		"clock": func(r *request) { r.Operations = append(r.Operations, tail(9, "PRIVATE")) },
		"binding": func(r *request) {
			s := stage(12)
			s.Summary.Binding.Generation = 1
			r.Operations = append(r.Operations, s)
		},
		"binding-bytes": func(r *request) {
			s := stage(12)
			s.Summary.Binding.Prefix = "different"
			r.Operations = append(r.Operations, s)
		},
		"double-stage": func(r *request) { r.Operations = append(r.Operations, stage(12), stage(13)) },
		"occupancy":    func(r *request) { s := tail(12, "x"); s.Occupancy.Capacity = 0; r.Operations = append(r.Operations, s) },
		"used":         func(r *request) { s := tail(12, "x"); s.Occupancy.Used = 11; r.Operations = append(r.Operations, s) },
		"combined-budget": func(r *request) {
			r.Initial.InputByteLimit = 20
			r.Operations = append(r.Operations, tail(12, "long tail"))
		},
		"activation-budget": func(r *request) {
			r.Initial.InputByteLimit = 20
			s := stage(12)
			s.Summary.Text = strings.Repeat("a", 20)
			r.Operations = append(r.Operations, s, tail(100, "x"))
		},
		"extra-field": func(r *request) {
			s := tail(12, "x")
			s.Summary = stage(12).Summary
			r.Operations = append(r.Operations, s)
		},
		"unknown-op": func(r *request) { r.Operations = append(r.Operations, operation{Type: "unknown"}) },
		"summary-size": func(r *request) {
			s := stage(12)
			s.Summary.Text = strings.Repeat("a", surface.MaxPrefixSummaryBytes+1)
			r.Operations = append(r.Operations, s)
		},
		"summary-runes": func(r *request) {
			s := stage(12)
			s.Summary.Text = strings.Repeat("a", surface.MaxPrefixSummaryRunes+1)
			r.Operations = append(r.Operations, s)
		},
	}
	for name, change := range cases {
		t.Run(name, func(t *testing.T) {
			r := fixture()
			r.Operations = []operation{tail(11, "valid")}
			change(&r)
			invoke(t, encode(t, r), false)
		})
	}
}

func TestExecutableStrictJSON(t *testing.T) {
	good := string(encode(t, fixture()))
	tests := []string{
		"", "[]", "null", "{}", good + "{}", good + " false", good[:len(good)-1],
		strings.Replace(good, `"operations":[]`, `"operations":[],"operations":[]`, 1),
		strings.Replace(good, `"operations":[]`, `"operations":[],"oper\u0061tions":[]`, 1),
		strings.Replace(good, `"prefix":`, `"Prefix":`, 1),
		strings.Replace(good, `"prefix":`, `"unknown":`, 1),
		strings.Replace(good, `"now_ms":10`, `"now_ms":10,"now_ms":10`, 1),
		strings.Replace(good, `"now_ms":10`, `"now_ms":18446744073709551616`, 1),
		strings.Replace(good, `"now_ms":10`, `"now_ms":-1`, 1),
		strings.Replace(good, `"now_ms":10`, `"now_ms":1e1`, 1),
		strings.Replace(good, `"cut_bytes":8`, `"cut_bytes":9223372036854775808`, 1),
		strings.Replace(good, `"now_ms":10`, `"now_ms":null`, 1),
		strings.Replace(good, `"operations":[]`, `"operations":null`, 1),
		strings.Replace(good, `"operations":[]`, `"snapshot":null,"operations":[]`, 1),
		strings.Replace(good, `"prefix":"history\nKEEP\n"`, `"prefix":"\ud800"`, 1),
		strings.Replace(good, `"prefix":"history\nKEEP\n"`, `"prefix":"\udc00"`, 1),
		strings.Replace(good, `"prefix":"history\nKEEP\n"`, "\"prefix\":\"\xff\"", 1),
		strings.Replace(good, `"operations":[]`, `"operations":[{"type":"stage","now_ms":10,"summary":null}]`, 1),
		strings.Replace(good, `"operations":[]`, `"operations":[{"type":"assemble","now_ms":10,"user_tail":"x","occupancy":{"Used":1,"Capacity":10,"extra":0}}]`, 1),
		good + strings.Repeat(" ", maxInput),
	}
	for i, s := range tests {
		t.Run(string(rune('A'+i)), func(t *testing.T) { invoke(t, []byte(s), false) })
	}
	invoke(t, []byte(good), false, "--help")
	// Valid paired escapes are preserved as their UTF-8 value, not rejected.
	r := fixture()
	r.Initial.StableSystem = "😀"
	b := bytes.Replace(encode(t, r), []byte("😀"), []byte(`\ud83d\ude00`), 1)
	invoke(t, b, true)
}

func TestExecutableBounds(t *testing.T) {
	r := fixture()
	for i := 0; i < maxOperations; i++ {
		r.Operations = append(r.Operations, tail(10, "x"))
	}
	if len(run(t, r).Results) != maxOperations {
		t.Fatal("operation boundary")
	}
	r.Operations = append(r.Operations, tail(10, "x"))
	invoke(t, encode(t, r), false)
	r = fixture()
	r.Initial.InputByteLimit = len(r.Initial.Prefix) + len(r.Initial.StableSystem) + 2
	r.Operations = []operation{tail(10, "é")}
	run(t, r)
	r.Operations = []operation{tail(10, "éx")}
	invoke(t, encode(t, r), false)
	r = fixture()
	b := encode(t, r)
	b = append(b, bytes.Repeat([]byte(" "), maxInput-len(b))...)
	invoke(t, b, true)
	invoke(t, append(b, ' '), false)
	r = fixture()
	r.Initial.InputByteLimit = surface.MaxCompactingPromptInputBytes
	r.Operations = []operation{tail(10, strings.Repeat("x", surface.MaxCompactingPromptInputBytes-len(r.Initial.Prefix)-len(r.Initial.StableSystem)))}
	run(t, r)
	// JSON escaping and repeated requests count toward the aggregate output bound.
	r = fixture()
	r.Initial.InputByteLimit = surface.MaxCompactingPromptInputBytes
	for i := 0; i < maxOperations; i++ {
		r.Operations = append(r.Operations, tail(10, strings.Repeat("<", 12000)))
	}
	invoke(t, encode(t, r), false)
}

func TestExecutableRestoreRefusal(t *testing.T) {
	out := run(t, fixture())
	for _, change := range []func(*surface.CompactingPromptSnapshot){
		func(s *surface.CompactingPromptSnapshot) { s.Version = 2 },
		func(s *surface.CompactingPromptSnapshot) { s.Controller.Prefix = "forged" },
		func(s *surface.CompactingPromptSnapshot) { s.InputByteLimit = 0 },
		func(s *surface.CompactingPromptSnapshot) {
			s.Controller.Staged = stage(10).Summary
			s.Controller.Staged.Binding.Generation = 2
		},
	} {
		s := out.Snapshot
		change(&s)
		invoke(t, encode(t, request{Snapshot: &s, Operations: []operation{}}), false)
	}
	r := fixture()
	r.Snapshot = &out.Snapshot
	invoke(t, encode(t, r), false)
}

func TestExecuteRefusalHasNoCandidatePublication(t *testing.T) {
	// The subprocess boundary provides no resumable state on failure; retry the
	// identical trusted snapshot after each refusal to prove it is untouched.
	r := fixture()
	r.Operations = []operation{stage(10)}
	saved := run(t, r).Snapshot
	bad := tail(100, strings.Repeat("x", 1024))
	before := encode(t, request{Snapshot: &saved, Operations: []operation{bad}})
	if out, err := execute(bytes.NewReader(before)); err == nil || out != nil {
		t.Fatal("published failed candidate")
	}
	good := run(t, request{Snapshot: &saved, Operations: []operation{tail(100, "x")}})
	if good.Results[0].Status != "activated" || good.Snapshot.Controller.Generation != 1 {
		t.Fatal("candidate consumed")
	}
}

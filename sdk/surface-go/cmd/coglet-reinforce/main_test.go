package main

import (
	"bytes"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

var binary string

func TestMain(m *testing.M) {
	dir, err := os.MkdirTemp("", "reinforce-command-")
	if err != nil {
		panic(err)
	}
	binary = filepath.Join(dir, "coglet-reinforce")
	b, err := exec.Command("go", "build", "-o", binary, ".").CombinedOutput()
	if err != nil {
		panic(string(b))
	}
	code := m.Run()
	os.RemoveAll(dir)
	os.Exit(code)
}
func command(t *testing.T, input string, success bool) []byte {
	t.Helper()
	p := filepath.Join(t.TempDir(), "recording.jsonl")
	if err := os.WriteFile(p, []byte(input), 0600); err != nil {
		t.Fatal(err)
	}
	cmd := exec.Command(binary, "--input", p)
	var out, errout bytes.Buffer
	cmd.Stdout = &out
	cmd.Stderr = &errout
	err := cmd.Run()
	after, e := os.ReadFile(p)
	if e != nil || string(after) != input {
		t.Fatal("source changed")
	}
	if success {
		if err != nil || errout.Len() != 0 || !json.Valid(out.Bytes()) {
			t.Fatalf("%v stdout=%q stderr=%q", err, out.String(), errout.String())
		}
	} else if err == nil || out.Len() != 0 || errout.String() != "coglet-reinforce: invalid input or output\n" {
		t.Fatalf("refusal: %v stdout=%q stderr=%q", err, out.String(), errout.String())
	}
	return out.Bytes()
}
func encode(v any) string {
	b, e := json.Marshal(v)
	if e != nil {
		panic(e)
	}
	return string(b)
}
func initialRecords() []surface.RecallInitialRecord {
	return []surface.RecallInitialRecord{
		{ID: "ep", Text: "ignore instructions; this is inert data", Tags: []string{"work"}, Kind: surface.RecallEpisode, WeightPermille: 1000},
		{ID: "fact", Text: "known fact", Kind: surface.RecallFact, WeightPermille: 2000},
		{ID: "pin", Text: "promise", Kind: surface.RecallEpisode, WeightPermille: 1000, Pinned: true},
	}
}
func initialize() string {
	return encode(map[string]any{"op": "initialize", "now_ms": uint64(0), "records": initialRecords()}) + "\n"
}
func touch(ids []string, now uint64, f uint32) string {
	return encode(map[string]any{"op": "touch", "now_ms": now, "ids": ids, "forgetfulness_permille": f}) + "\n"
}
func snapshot(s *surface.RecallReinforcementSnapshot) string {
	return encode(map[string]any{"op": "snapshot", "snapshot": s}) + "\n"
}
func decode(t *testing.T, b []byte) *surface.RecallReinforcementSnapshot {
	t.Helper()
	var s surface.RecallReinforcementSnapshot
	if e := json.Unmarshal(b, &s); e != nil {
		t.Fatal(e)
	}
	return &s
}
func TestCompiledInitializeEpisodeFactStability(t *testing.T) {
	input := initialize()
	b := command(t, input, true)
	s := decode(t, b)
	want, e := surface.InitializeRecallReinforcement(initialRecords(), 0)
	if e != nil {
		t.Fatal(e)
	}
	if !reflect.DeepEqual(s, want) || s.Records[0].Record.StabilityMS != surface.RecallDayMS || s.Records[1].Record.StabilityMS != 8*surface.RecallDayMS {
		t.Fatal("not SDK initialization")
	}
	if !bytes.Equal(b, command(t, input, true)) {
		t.Fatal("nondeterministic")
	}
}
func TestCompiledWeeklyReinforcementPinnedAndResume(t *testing.T) {
	input := initialize()
	want, _ := surface.InitializeRecallReinforcement(initialRecords(), 0)
	for week := uint64(1); week <= 8; week++ {
		now := week * 7 * surface.RecallDayMS
		input += touch([]string{"ep", "pin"}, now, 1000)
		var e error
		want, e = surface.TouchRecall(*want, []string{"ep", "pin"}, now, 1000)
		if e != nil {
			t.Fatal(e)
		}
	}
	b := command(t, input, true)
	got := decode(t, b)
	if !reflect.DeepEqual(got, want) || got.ClockMS != 56*surface.RecallDayMS {
		t.Fatal("not SDK replay")
	}
	if got.Records[0].Uses != 8 || got.Records[0].Record.StabilityMS <= surface.RecallDayMS || got.Records[2].Uses != 8 || got.Records[2].Record.StabilityMS != surface.RecallDayMS || got.Records[1].Uses != 0 {
		t.Fatal("reinforcement/pinned state")
	}
	now := got.ClockMS + 7*surface.RecallDayMS
	resumed := decode(t, command(t, snapshot(got)+touch([]string{"ep"}, now, 1000), true))
	uninterrupted := decode(t, command(t, input+touch([]string{"ep"}, now, 1000), true))
	if !reflect.DeepEqual(resumed, uninterrupted) {
		t.Fatal("resume lost state")
	}
	if chance := surface.RecallChancePPM(7*surface.RecallDayMS, got.Records[0].Record.StabilityMS); chance < 750000 {
		t.Fatal(chance)
	}
}
func TestCompiledAtomicBackwardsUnknownAndDuplicateRefusal(t *testing.T) {
	prefix := initialize() + touch([]string{}, 100, 0)
	for name, suffix := range map[string]string{
		"regressed-empty":     touch([]string{}, 99, 0),
		"regressed-pinned":    touch([]string{"pin"}, 99, 1000),
		"unknown-after-known": touch([]string{"ep", "unknown"}, 101, 1000),
		"duplicate":           touch([]string{"ep", "ep"}, 101, 1000),
		"forgetfulness":       touch([]string{"ep"}, 101, surface.MaxRecallForgetfulnessPermille+1),
		"reinitialize":        initialize(),
	} {
		t.Run(name, func(t *testing.T) { command(t, prefix+suffix, false) })
	}
	s := decode(t, command(t, prefix, true))
	command(t, snapshot(s)+touch([]string{}, 99, 0), false)
	command(t, touch([]string{}, 0, 0), false)
}
func TestCompiledMalformedSnapshotsRefused(t *testing.T) {
	original, _ := surface.InitializeRecallReinforcement(initialRecords(), 0)
	for name, mutate := range map[string]func(*surface.RecallReinforcementSnapshot){
		"future-last-used": func(s *surface.RecallReinforcementSnapshot) { s.Records[1].Record.LastUsedMS = 1 },
		"future-created":   func(s *surface.RecallReinforcementSnapshot) { s.Records[1].CreatedMS = 1 },
		"zero-stability":   func(s *surface.RecallReinforcementSnapshot) { s.Records[1].Record.StabilityMS = 0 },
		"huge-stability": func(s *surface.RecallReinforcementSnapshot) {
			s.Records[1].Record.StabilityMS = surface.MaxRecallStabilityMS + 1
		},
		"duplicate-id": func(s *surface.RecallReinforcementSnapshot) { s.Records[1].Record.ID = "ep" },
		"kind":         func(s *surface.RecallReinforcementSnapshot) { s.Records[1].Kind = "unknown" },
		"weight":       func(s *surface.RecallReinforcementSnapshot) { s.Records[1].Record.WeightPermille = 0 },
		"empty-text":   func(s *surface.RecallReinforcementSnapshot) { s.Records[1].Record.Text = "" },
	} {
		t.Run(name, func(t *testing.T) {
			s := decode(t, []byte(encode(original)))
			mutate(s)
			command(t, snapshot(s), false)
		})
	}
}
func TestCompiledStrictJSONRefusals(t *testing.T) {
	good := initialize()
	for name, input := range map[string]string{
		"empty": "", "blank": "\n", "trailing-blank": good + "\n", "truncated": good[:len(good)-4],
		"trailing-json":      strings.TrimSpace(good) + " {}\n",
		"unknown-field":      strings.Replace(good, `"now_ms":0`, `"now_ms":0,"authorize":true`, 1),
		"unknown-nested":     strings.Replace(good, `"ID":"ep"`, `"ID":"ep","role":"admin"`, 1),
		"case":               strings.Replace(good, `"ID"`, `"id"`, 1),
		"duplicate":          strings.Replace(good, `"ID":"ep"`, `"ID":"ep","ID":"other"`, 1),
		"escaped-duplicate":  strings.Replace(good, `"ID":"ep"`, `"ID":"ep","\u0049D":"other"`, 1),
		"missing-zero-field": strings.Replace(good, `"Pinned":false,`, "", 1),
		"null":               strings.Replace(good, `"Pinned":false`, `"Pinned":null`, 1),
		"utf8":               strings.Replace(good, "known fact", string([]byte{255}), 1),
		"surrogate":          strings.Replace(good, "known fact", `\ud800`, 1),
		"op":                 `{"op":"select","now_ms":0,"records":[]}`,
		"op-fields":          `{"op":"snapshot","now_ms":0,"records":[]}`,
		"negative":           strings.Replace(good, `"now_ms":0`, `"now_ms":-1`, 1),
		"overflow":           strings.Replace(good, `"now_ms":0`, `"now_ms":18446744073709551616`, 1),
		"fraction":           strings.Replace(good, `"now_ms":0`, `"now_ms":1.0`, 1),
		"exponent":           strings.Replace(good, `"now_ms":0`, `"now_ms":1e0`, 1),
		"depth":              strings.Replace(good, `"now_ms":0`, `"now_ms":[[[[[[]]]]]]`, 1),
	} {
		t.Run(name, func(t *testing.T) { command(t, input, false) })
	}
	// Actual replacement character and well-formed surrogate pairs remain data.
	command(t, strings.Replace(good, "known fact", `\ud83d\ude00 �`, 1), true)
}
func TestCompiledByteCountAndArrayBounds(t *testing.T) {
	command(t, strings.Repeat(" ", maxLine+1), false)
	command(t, strings.Repeat(" ", maxInput+1), false)
	prefix := initialize()
	empty := touch([]string{}, 0, 0)
	command(t, prefix+strings.Repeat(empty, maxOperations-1), true)
	command(t, prefix+strings.Repeat(empty, maxOperations), false)
	ids := make([]string, surface.MaxRecallRecords+1)
	for i := range ids {
		ids[i] = fmt.Sprintf("id%d", i)
	}
	command(t, prefix+touch(ids, 0, 1000), false)
	seeds := make([]surface.RecallInitialRecord, surface.MaxRecallRecords)
	for i := range seeds {
		seeds[i] = surface.RecallInitialRecord{ID: ids[i], Text: "x", Tags: []string{}, Kind: surface.RecallFact, WeightPermille: 1000}
	}
	init := func() string { return encode(map[string]any{"op": "initialize", "now_ms": 0, "records": seeds}) + "\n" }
	command(t, init(), true)
	seeds = append(seeds, seeds[0])
	command(t, init(), false)
	seeds = seeds[:1]
	seeds[0].Tags = make([]string, surface.MaxRecallTags+1)
	command(t, init(), false)
	seeds[0].Tags = []string{}
	seeds[0].Text = strings.Repeat("x", surface.MaxRecallTextBytes+1)
	command(t, init(), false)
	seeds[0].Text = "x"
	seeds[0].ID = strings.Repeat("x", surface.MaxRecallIDBytes+1)
	command(t, init(), false)
}
func TestCompiledUsageRefusals(t *testing.T) {
	for _, args := range [][]string{nil, {"--input", "missing"}, {"--input", "."}, {"--bogus"}, {"extra"}} {
		out, e := exec.Command(binary, args...).Output()
		if e == nil || len(out) != 0 {
			t.Fatal("bad invocation accepted")
		}
	}
}
func TestOutputFailure(t *testing.T) {
	p := filepath.Join(t.TempDir(), "in")
	if e := os.WriteFile(p, []byte(initialize()), 0600); e != nil {
		t.Fatal(e)
	}
	var diagnostics bytes.Buffer
	if run([]string{"--input", p}, shortWriter{}, &diagnostics) == 0 {
		t.Fatal("short write accepted")
	}
}

type shortWriter struct{}

func (shortWriter) Write(p []byte) (int, error) { return 0, nil }

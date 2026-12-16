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
)

var command string

func TestMain(m *testing.M) {
	dir, err := os.MkdirTemp("", "watch-replay-test-")
	if err != nil {
		panic("test directory unavailable")
	}
	command = filepath.Join(dir, "coglet-watch-replay")
	build := exec.Command("go", "build", "-o", command, ".")
	if out, err := build.CombinedOutput(); err != nil {
		os.RemoveAll(dir)
		panic(string(out))
	}
	code := m.Run()
	os.RemoveAll(dir)
	os.Exit(code)
}

func fixture(t *testing.T, expr, trace string) (string, string) {
	t.Helper()
	dir := t.TempDir()
	e, s := filepath.Join(dir, "expr.json"), filepath.Join(dir, "trace.json")
	for p, raw := range map[string]string{e: expr, s: trace} {
		if err := os.WriteFile(p, []byte(raw), 0400); err != nil {
			t.Fatal(err)
		}
	}
	return e, s
}

func invoke(e, s string, extra ...string) ([]byte, []byte, error) {
	args := append([]string{"--expr", e, "--trace", s}, extra...)
	cmd := exec.Command(command, args...)
	var stdout, stderr bytes.Buffer
	cmd.Stdout, cmd.Stderr = &stdout, &stderr
	err := cmd.Run()
	return stdout.Bytes(), stderr.Bytes(), err
}

func success(t *testing.T, expr, trace, want string) {
	t.Helper()
	e, s := fixture(t, expr, trace)
	out, stderr, err := invoke(e, s)
	if err != nil || len(stderr) != 0 || string(out) != want+"\n" {
		t.Fatal("unexpected command result")
	}
}

const changed = `{"op":"Changed","expr":{"op":"Read","pointer":""}}`

func TestCommandReplaysChanged(t *testing.T) {
	success(t, changed, `[false,false,true]`, `[false,false,true]`)
}

func TestCommandPreservesHistoryDistinction(t *testing.T) {
	success(t, changed, `[null,null,false,null]`, `[false,false,true,true]`)
	// No history short-circuits Changed; recorded null does not. This must
	// fail only at step two and publish none of the first step's result.
	e, s := fixture(t, `{"op":"Changed","expr":{"op":"Read","pointer":"/x"}}`, `[null,{"x":1}]`)
	out, stderr, err := invoke(e, s)
	if err == nil || len(out) != 0 || string(stderr) != "coglet-watch-replay: invalid input\n" {
		t.Fatal("recorded null was treated as absent history")
	}
}

func TestCommandUsesSharedCorpus(t *testing.T) {
	raw, err := os.ReadFile("../../../fast-loop/tests/fixtures/exprs.json")
	if err != nil {
		t.Fatal(err)
	}
	var cases []struct {
		Name                        string
		Observation, Expr, Expected json.RawMessage
		Invalid                     bool
	}
	if json.Unmarshal(raw, &cases) != nil || len(cases) < 13 {
		t.Fatal("shared corpus unavailable or truncated")
	}
	for _, c := range cases {
		t.Run(c.Name, func(t *testing.T) {
			e, s := fixture(t, string(c.Expr), "["+string(c.Observation)+"]")
			out, stderr, err := invoke(e, s)
			if c.Invalid {
				if err == nil || len(out) != 0 || string(stderr) != "coglet-watch-replay: invalid input\n" {
					t.Fatal("invalid corpus case accepted")
				}
				return
			}
			var got, want any
			if err != nil || len(stderr) != 0 || json.Unmarshal(out, &got) != nil || json.Unmarshal([]byte("["+string(c.Expected)+"]"), &want) != nil || !reflect.DeepEqual(got, want) {
				t.Fatal("corpus result mismatch")
			}
		})
	}
}

func TestCommandRefusesAtomically(t *testing.T) {
	literal := `{"op":"Literal","value":true}`
	for _, c := range []struct {
		name, expr, trace, category string
		args                        []string
	}{
		{"final syntax", literal, `[{}, {"secret":"PRIVATE_SENTINEL"`, "invalid input", nil},
		{"final duplicate", literal, `[{}, {"secret":1,"secret":2}]`, "invalid input", nil},
		{"AST duplicate", `{"op":"Literal","value":true,"value":false}`, `[{}]`, "invalid input", nil},
		{"missing kernel", `{"op":"Changed","expr":{"op":"Call","name":"PRIVATE_SENTINEL","args":[]}}`, `[{},{}]`, "missing kernel", nil},
		{"invalid AST", `{"op":"PRIVATE_SENTINEL"}`, `[{}]`, "invalid input", nil},
		{"late invalid value", `{"op":"Read","pointer":"/x"}`, `[{"x":true},{"x":1.5}]`, "invalid input", nil},
		{"operations zero", literal, `[{}]`, "limit exhausted", []string{"--operations", "0"}},
		{"operations above cap", literal, `[{}]`, "limit exhausted", []string{"--operations", "1000001"}},
		{"too many steps", literal, `[` + strings.Repeat(`{},`, maxSteps) + `{}]`, "limit exhausted", nil},
		{"empty trace", literal, `[]`, "invalid input", nil},
		{"trailing trace", literal, `[{}] null`, "invalid input", nil},
		{"not array", literal, `{}`, "invalid input", nil},
		{"trace size", literal, `[` + strings.Repeat(" ", maxTraceBytes) + `{}]`, "limit exhausted", nil},
		{"AST size", strings.Repeat(" ", 1<<20) + literal, `[{}]`, "limit exhausted", nil},
		{"value size", `{"op":"Read","pointer":""}`, `["` + strings.Repeat("x", 65536) + `"]`, "limit exhausted", nil},
		{"aggregate output", `{"op":"Read","pointer":""}`, `[` + strings.Repeat(`"`+strings.Repeat("x", 32768)+`",`, 32) + `null]`, "limit exhausted", nil},
		{"nodes", literal, `[[` + strings.Repeat(`null,`, 16384) + `null]]`, "limit exhausted", nil},
		{"depth", literal, `[` + strings.Repeat(`[`, 193) + `0` + strings.Repeat(`]`, 193) + `]`, "limit exhausted", nil},
	} {
		t.Run(c.name, func(t *testing.T) {
			e, s := fixture(t, c.expr, c.trace)
			out, stderr, err := invoke(e, s, c.args...)
			if err == nil || len(out) != 0 || string(stderr) != "coglet-watch-replay: "+c.category+"\n" {
				t.Fatal("refusal was not atomic and sanitized")
			}
		})
	}
}

func TestCommandReadOnly(t *testing.T) {
	e, s := fixture(t, changed, `[null,false,true]`)
	dir := filepath.Dir(e)
	before, err := os.ReadDir(dir)
	if err != nil {
		t.Fatal(err)
	}
	eb, _ := os.ReadFile(e)
	sb, _ := os.ReadFile(s)
	for _, extra := range [][]string{nil, {"--operations", "0"}} {
		out1, stderr1, err1 := invoke(e, s, extra...)
		out2, stderr2, err2 := invoke(e, s, extra...)
		if !bytes.Equal(out1, out2) || !bytes.Equal(stderr1, stderr2) || (err1 == nil) != (err2 == nil) {
			t.Fatal("nondeterministic command")
		}
	}
	after, _ := os.ReadDir(dir)
	ea, _ := os.ReadFile(e)
	sa, _ := os.ReadFile(s)
	if !reflect.DeepEqual(before, after) || !bytes.Equal(eb, ea) || !bytes.Equal(sb, sa) {
		t.Fatal("command changed its inputs or directory")
	}
}

func TestCommandArgumentsAndFiles(t *testing.T) {
	e, s := fixture(t, `{"op":"Literal","value":true}`, `[{}]`)
	for _, args := range [][]string{{}, {"--expr", e}, {"--expr", e, "--trace", s, "PRIVATE_SENTINEL"}, {"--PRIVATE_SENTINEL"}, {"--expr", e, "--trace", s, "--operations", "PRIVATE_SENTINEL"}, {"--expr", filepath.Dir(e), "--trace", s}} {
		cmd := exec.Command(command, args...)
		var out, stderr bytes.Buffer
		cmd.Stdout, cmd.Stderr = &out, &stderr
		if cmd.Run() == nil || out.Len() != 0 || stderr.String() != "coglet-watch-replay: invalid input\n" {
			t.Fatal("argument or file refusal leaked data")
		}
	}
	link := filepath.Join(t.TempDir(), "link")
	if os.Symlink(e, link) != nil {
		t.Fatal("symlink fixture failed")
	}
	out, stderr, err := invoke(link, s)
	if err == nil || len(out) != 0 || string(stderr) != "coglet-watch-replay: invalid input\n" {
		t.Fatal("nonregular input accepted")
	}
}

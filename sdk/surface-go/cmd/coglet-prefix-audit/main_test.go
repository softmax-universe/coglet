package main

import (
	"bytes"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"strings"
	"syscall"
	"testing"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

func rec(stream string, accepted bool, system *string) string {
	r := map[string]any{"stream_id": stream, "accepted": accepted}
	if system != nil {
		r["system"] = *system
	}
	b, _ := json.Marshal(r)
	return string(b) + "\n"
}
func str(s string) *string   { return &s }
func digest(s string) string { d := sha256.Sum256([]byte(s)); return hex.EncodeToString(d[:]) }
func reports(t *testing.T, raw string) []warningLine {
	t.Helper()
	b, err := auditReader(strings.NewReader(raw), maxOutputBytes)
	if err != nil {
		t.Fatal(err)
	}
	var result []warningLine
	d := json.NewDecoder(bytes.NewReader(b))
	for {
		var w warningLine
		err := d.Decode(&w)
		if err == io.EOF {
			break
		}
		if err != nil {
			t.Fatal(err)
		}
		result = append(result, w)
	}
	return result
}
func runRaw(t *testing.T, raw []byte, wantCode int) []byte {
	t.Helper()
	path := filepath.Join(t.TempDir(), "PRIVATE_RECORDING")
	if err := os.WriteFile(path, raw, 0600); err != nil {
		t.Fatal(err)
	}
	var out, stderr bytes.Buffer
	code := run([]string{path}, &out, &stderr)
	if code != wantCode {
		t.Fatalf("code %d, want %d; stderr %q", code, wantCode, stderr.String())
	}
	if code == 2 && (out.Len() != 0 || stderr.String() != refusal) {
		t.Fatal("non-atomic or non-fixed refusal")
	}
	if code == 0 && stderr.Len() != 0 {
		t.Fatal("unexpected stderr")
	}
	after, err := os.ReadFile(path)
	if err != nil || !bytes.Equal(raw, after) {
		t.Fatal("input changed")
	}
	return out.Bytes()
}

func TestTransitions(t *testing.T) {
	raw := "\n \t\r\n" + rec("private", false, str("")) + rec("private", true, nil) + rec("private", true, str("")) +
		rec("other", false, nil) + rec("other", true, str("Q")) + rec("private", false, str("REJECTED")) +
		rec("private", true, nil) + rec("private", true, str("")) + rec("private", true, str("A")) +
		rec("other", true, str("R")) + rec("private", true, str(""))
	got := reports(t, raw)
	want := []warningLine{
		{10, digest(""), 11, 1, digest("A")},
		{7, digest("Q"), 12, 2, digest("R")},
		{11, digest("A"), 13, 1, digest("")},
	}
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("got %+v; want %+v", got, want)
	}
}

func TestByteExactAndCopiedStateIsolation(t *testing.T) {
	for _, pair := range [][2]string{{"é", "e\u0301"}, {"雪😀", "雪😀 "}, {"a\nb", "a\r\nb"}, {"a\x00b", "ab"}, {"x", " x"}} {
		got := reports(t, rec("a", true, &pair[0])+rec("a", true, &pair[1]))
		if len(got) != 1 || got[0].PreviousSHA256 != digest(pair[0]) || got[0].SystemSHA256 != digest(pair[1]) {
			t.Fatal("byte-exact mismatch")
		}
	}
	first, _ := surface.ObservePromptPrefix(surface.PromptPrefixState{}, str("A"), true)
	copied := streamState{prefix: first, previous: 1, ordinal: 1}
	other := copied
	other.prefix, _ = surface.ObservePromptPrefix(other.prefix, str("B"), true)
	if copied.prefix != first || other.prefix == copied.prefix {
		t.Fatal("copied state aliases")
	}
	_, warning := surface.ObservePromptPrefix(copied.prefix, str("A"), true)
	if warning != nil {
		t.Fatal("copy changed source baseline")
	}
	// Proper surrogate pairs and literal U+FFFD remain valid, escaped backslashes
	// must not be confused with Unicode escapes.
	reports(t, `{"stream_id":"\ud83d\ude00","accepted":true,"system":"\ud83d\ude00"}`+"\n"+
		`{"stream_id":"😀","accepted":true,"system":"�\\ud800"}`)
}

func TestStrictRefusalAndPrivacy(t *testing.T) {
	prefix := rec("PRIVATE_MARKER", true, str("PRIVATE_MARKER")) + rec("PRIVATE_MARKER", true, str("changed"))
	invalid := []string{"", "\n \t\r\n", "{", "[]", "null", "{}", "\xff", "\xef\xbb\xbf{}",
		`{"stream_id":"a","accepted":true} {}`, `{"stream_id":"a","accepted":true}null`,
		`{"stream_id":"a","accepted":true,"accepted":false}`,
		`{"stream_id":"a","accepted":true,"\u0061ccepted":false}`,
		`{"stream_id":"a","accepted":true,"system":"x","system":"y"}`,
		`{"stream_id":"a","accepted":false,"system":"\ud800"}`,
		`{"stream_id":"\udfff","accepted":true}`,
		`{"stream_id":"a","accepted":true,"system":"\ud800\u0061"}`,
		`{"stream_id":"a","accepted":true,"system":"\ud800\ud800"}`,
		`{"stream_id":"a","accepted":true,"system":"\udc00\ud800"}`,
		`{"stream_id":"a","accepted":true,"system":"\uZZZZ"}`,
		`{"stream_id":"a","accepted":true,"extra":{"k":1,"k":2}}`,
		`{"stream_id":"a","accepted":true,"system":"` + string([]byte{0xed, 0xa0, 0x80}) + `"}`,
		`{"stream_id":"a","accepted":true,"system":"x` + "\x00" + `"}`,
	}
	for _, field := range []string{"stream_id", "accepted", "system"} {
		for _, value := range []string{"null", "1", "1.0", "1e0", "0", "-1", "NaN", "Infinity", "-Infinity", "[]", "{}", "\"text\"", "true", "false"} {
			if field == "accepted" && (value == "true" || value == "false") {
				continue
			}
			if field != "accepted" && value == `"text"` {
				continue
			}
			fields := map[string]json.RawMessage{"stream_id": json.RawMessage(`"a"`), "accepted": json.RawMessage("true"), "system": json.RawMessage(`"x"`)}
			fields[field] = json.RawMessage(value)
			// Construct manually, including invalid JSON constants.
			invalid = append(invalid, fmt.Sprintf(`{"stream_id":%s,"accepted":%s,"system":%s}`, fields["stream_id"], fields["accepted"], fields["system"]))
		}
	}
	invalid = append(invalid, `{"stream_id":"","accepted":true}`, `{"stream_id":"a"}`, `{"accepted":true}`)
	for i, bad := range invalid {
		t.Run(fmt.Sprint(i), func(t *testing.T) {
			runRaw(t, []byte(bad), 2)
			// Empty or whitespace-only tails are valid after earlier records.
			if bad != "" && !blank([]byte(bad)) {
				runRaw(t, []byte(prefix+bad), 2)
			}
		})
	}
	out := runRaw(t, []byte(prefix), 0)
	if bytes.Contains(out, []byte("PRIVATE_MARKER")) || bytes.Contains(out, []byte("changed")) {
		t.Fatal("plaintext leak")
	}
}

func TestEveryResourceBoundary(t *testing.T) {
	base := strings.TrimSuffix(rec("a", true, str("A")), "\n")
	exactLine := base + strings.Repeat(" ", maxLineBytes-len(base)-1) + "\n"
	for _, raw := range []string{exactLine, exactLine[:len(exactLine)-1], strings.Repeat(exactLine, 16),
		rec(strings.Repeat("x", maxStreamBytes), true, nil), rec(strings.Repeat("雪", 85)+"x", true, nil),
		"\n" + strings.Repeat(rec("a", true, nil), maxRecords)} {
		runRaw(t, []byte(raw), 0)
	}
	for _, raw := range []string{exactLine[:len(exactLine)-1] + " \n", strings.Repeat(" ", maxLineBytes+1),
		strings.Repeat(exactLine, 16) + "\n", rec(strings.Repeat("x", maxStreamBytes+1), true, nil),
		rec(strings.Repeat("雪", 86), false, nil), strings.Repeat(rec("a", true, nil), maxRecords+1)} {
		runRaw(t, []byte(raw), 2)
	}
	var streams strings.Builder
	for i := 0; i < maxStreams; i++ {
		streams.WriteString(rec(fmt.Sprint(i), false, nil))
	}
	runRaw(t, []byte(streams.String()), 0)
	runRaw(t, []byte(streams.String()+rec("over", false, nil)), 2)
	pair := rec("a", true, str("A")) + rec("a", true, str("B"))
	output, err := auditReader(strings.NewReader(pair), maxOutputBytes)
	if err != nil {
		t.Fatal(err)
	}
	exact, err := auditReader(strings.NewReader(pair), len(output))
	if err != nil || !bytes.Equal(exact, output) {
		t.Fatal("exact output boundary")
	}
	if b, err := auditReader(strings.NewReader(pair), len(output)-1); err == nil || len(b) != 0 {
		t.Fatal("output overflow not atomic")
	}
	var alternating strings.Builder
	for i := 0; i < maxRecords; i++ {
		alternating.WriteString(rec("a", true, str(fmt.Sprint(i%2))))
	}
	runRaw(t, []byte(alternating.String()), 2)
}

type trackingReader struct {
	data       []byte
	read       int
	maxRequest int
}

func (r *trackingReader) Read(b []byte) (int, error) {
	if len(b) > r.maxRequest {
		r.maxRequest = len(b)
	}
	if len(r.data) == 0 {
		return 0, io.EOF
	}
	n := copy(b, r.data)
	r.data = r.data[n:]
	r.read += n
	return n, nil
}
func TestReadsBoundedBeforeAllocation(t *testing.T) {
	for _, size := range []int{maxLineBytes + 100, maxTotalBytes + 100} {
		raw := bytes.Repeat([]byte(" "), size)
		if size > maxTotalBytes {
			for i := maxLineBytes - 1; i < len(raw); i += maxLineBytes {
				raw[i] = '\n'
			}
		}
		r := &trackingReader{data: raw}
		if b, err := auditReader(r, maxOutputBytes); err == nil || len(b) != 0 {
			t.Fatal("overflow accepted")
		}
		want := maxLineBytes + 1
		if size > maxTotalBytes {
			want = maxTotalBytes + 1
		}
		if r.read != want || r.maxRequest > maxLineBytes+1 {
			t.Fatalf("reads=%d request=%d want=%d", r.read, r.maxRequest, want)
		}
	}
}

func TestCLIAndNonregularFiles(t *testing.T) {
	dir := t.TempDir()
	fifo := filepath.Join(dir, "fifo")
	if err := syscall.Mkfifo(fifo, 0600); err != nil {
		t.Fatal(err)
	}
	for _, args := range [][]string{nil, {"-"}, {"--unknown"}, {"PRIVATE_MISSING_PATH"}, {dir}, {fifo}, {"/dev/null"}, {"a", "b"}, {"--help", "extra"}} {
		var out, stderr bytes.Buffer
		if run(args, &out, &stderr) != 2 || out.Len() != 0 || stderr.String() != refusal {
			t.Fatal("CLI refusal mismatch")
		}
	}
	var out, stderr bytes.Buffer
	if run([]string{"--help"}, &out, &stderr) != 0 || out.String() != help || stderr.Len() != 0 {
		t.Fatal("help mismatch")
	}
}

func TestPythonExampleGolden(t *testing.T) {
	python, err := exec.LookPath("python3")
	if err != nil {
		t.Fatal("python3 required for actual cross-language comparison")
	}
	root := filepath.Join("..", "..", "..", "surface-python")
	fixture := filepath.Join(root, "examples", "prefix_audit.jsonl")
	raw, err := os.ReadFile(fixture)
	if err != nil {
		t.Fatal(err)
	}
	local, err := os.ReadFile("example.jsonl")
	if err != nil || !bytes.Equal(local, raw) {
		t.Fatal("example differs from Python fixture")
	}
	// The CLI and its prefix helper use only stdlib, but the SDK package's
	// __init__ imports optional wire-codec dependencies before the Go CI job
	// installs them. Load the real CLI under a package namespace pointing to
	// the real source directory, without importing unrelated SDK APIs. -I -S
	// verifies this comparison needs neither site packages nor a user setup.
	bootstrap := `import pathlib, runpy, sys, types
p = types.ModuleType("coglet_surface")
p.__path__ = [str(pathlib.Path("coglet_surface").resolve())]
sys.modules["coglet_surface"] = p
sys.argv = ["coglet_surface.prefix_audit_cli", "examples/prefix_audit.jsonl"]
runpy.run_module("coglet_surface.prefix_audit_cli", run_name="__main__")
`
	cmd := exec.Command(python, "-I", "-S", "-c", bootstrap)
	cmd.Dir = root
	var stderr bytes.Buffer
	cmd.Stderr = &stderr
	expected, err := cmd.Output()
	if err != nil || stderr.Len() != 0 {
		t.Fatalf("Python execution failed: %v %s", err, stderr.String())
	}
	got := runRaw(t, raw, 0)
	if !bytes.Equal(expected, got) {
		t.Fatalf("actual Python/Go mismatch:\nPython %s\nGo %s", expected, got)
	}
	warnings := reports(t, string(raw))
	var indices []int
	for _, w := range warnings {
		indices = append(indices, w.RequestIndex)
	}
	if !reflect.DeepEqual(indices, []int{4, 6, 7}) {
		t.Fatal(indices)
	}
	t.Logf("actual Python vs Go: identical %d bytes; warnings at %v", len(got), indices)
}

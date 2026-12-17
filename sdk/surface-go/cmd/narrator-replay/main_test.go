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

var executable string

// Every acceptance test crosses the real command's argv/stdin/stdout/exit boundary.
func TestMain(m *testing.M) {
	dir, err := os.MkdirTemp("", "narrator-replay-test-")
	if err != nil {
		panic(err)
	}
	executable = filepath.Join(dir, "narrator-replay")
	build := exec.Command("go", "build", "-o", executable, ".")
	if output, err := build.CombinedOutput(); err != nil {
		os.RemoveAll(dir)
		fmt.Fprintf(os.Stderr, "build command: %v\n%s", err, output)
		os.Exit(1)
	}
	code := m.Run()
	os.RemoveAll(dir)
	os.Exit(code)
}

func invoke(t *testing.T, data []byte, args ...string) ([]byte, string, error) {
	t.Helper()
	cmd := exec.Command(executable, args...)
	cmd.Stdin = bytes.NewReader(data)
	var out, diagnostic bytes.Buffer
	cmd.Stdout, cmd.Stderr = &out, &diagnostic
	err := cmd.Run()
	return out.Bytes(), diagnostic.String(), err
}

func fixture(t *testing.T, count int) *surface.NarratorDiary {
	t.Helper()
	d := &surface.NarratorDiary{}
	for i := 0; i < count; i++ {
		_, err := d.RecordRun(surface.NarratorRunCompletion{
			RunID: fmt.Sprintf("synthetic-%d", i), Coglet: "synthetic-worker", AtMS: uint64(i),
			Outcome: surface.NarratorCompleted, Facts: []string{"read synthetic café 🦊 <data>"},
		})
		if err != nil {
			t.Fatal(err)
		}
	}
	return d
}

func decodeReport(t *testing.T, out []byte, diagnostic string, err error) report {
	t.Helper()
	if err != nil || diagnostic != "" {
		t.Fatalf("command: %v stderr=%q stdout=%q", err, diagnostic, out)
	}
	var r report
	if err := json.Unmarshal(out, &r); err != nil {
		t.Fatal(err)
	}
	return r
}

func TestCommandMultiEntryRoundtripAndDeterministicReplay(t *testing.T) {
	diary := fixture(t, 3)
	data := diary.Encode()
	out, diagnostic, err := invoke(t, data, "-recent", "2")
	r := decodeReport(t, out, diagnostic, err)
	boundary, text := diary.InjectRecent(2)
	if r.Entries != 3 || r.HeadDigest != diary.Entries()[2].Digest || r.ReplayBoundary != boundary || r.ReplayText != text {
		t.Fatalf("report mismatch: %+v", r)
	}
	expected, _ := json.Marshal(diary.Recent(2))
	actual, _ := json.Marshal(r.Recent)
	if !bytes.Equal(expected, actual) {
		t.Fatalf("recent entries: %s != %s", actual, expected)
	}
	replayed, err := r.ReplayBoundary.Replay(diary)
	if err != nil || replayed != text {
		t.Fatalf("replay: %q %v", replayed, err)
	}
	again, diagnostic, err := invoke(t, data, "-recent", "2")
	decodeReport(t, again, diagnostic, err)
	if !bytes.Equal(out, again) {
		t.Fatal("repeat output differs")
	}
	file := filepath.Join(t.TempDir(), "caller-export.jsonl")
	if err := os.WriteFile(file, data, 0600); err != nil {
		t.Fatal(err)
	}
	fromFile, diagnostic, err := invoke(t, []byte("not consulted"), "-input", file, "-recent", "2")
	decodeReport(t, fromFile, diagnostic, err)
	if !bytes.Equal(out, fromFile) {
		t.Fatal("file/stdin output differs")
	}
	after, err := os.ReadFile(file)
	if err != nil || !bytes.Equal(after, data) {
		t.Fatal("input file changed")
	}
}

func TestCommandRejectsMalformedDuplicateAndDrift(t *testing.T) {
	data := fixture(t, 2).Encode()
	first := bytes.SplitAfter(data, []byte("\n"))[0]
	cases := map[string][]byte{
		"malformed":          []byte("not json\n"),
		"duplicate-field":    bytes.Replace(data, []byte(`"index":0`), []byte(`"index":0,"index":0`), 1),
		"duplicate-run-line": append(append([]byte{}, first...), first...),
		"drift-text":         bytes.Replace(data, []byte("read synthetic"), []byte("edit synthetic"), 1),
		"drift-digest":       bytes.Replace(data, []byte(`"digest":"`), []byte(`"digest":"0`), 1),
		"drift-index":        bytes.Replace(data, []byte(`"index":0`), []byte(`"index":1`), 1),
		"unknown-field":      bytes.Replace(data, []byte(`"index":0`), []byte(`"extra":1,"index":0`), 1),
		"noncanonical-space": append([]byte(" "), data...),
		"missing-final-lf":   data[:len(data)-1],
		"crlf":               bytes.ReplaceAll(data, []byte("\n"), []byte("\r\n")),
		"invalid-utf8":       bytes.Replace(data, []byte("café"), []byte{'c', 0xff}, 1),
		"oversize-line":      []byte(strings.Repeat("x", surface.NarratorDiaryMaxLineBytes+1) + "\n"),
	}
	for name, input := range cases {
		t.Run(name, func(t *testing.T) {
			out, diagnostic, err := invoke(t, input)
			if err == nil || len(out) != 0 || diagnostic == "" {
				t.Fatalf("refusal: err=%v stdout=%q stderr=%q", err, out, diagnostic)
			}
		})
	}
}

func TestCommandUTF8ExactAndOverByteLimits(t *testing.T) {
	data := fixture(t, 1).Encode()
	// The cap counts UTF-8 bytes, not Unicode code points, and includes final LF.
	out, diagnostic, err := invoke(t, data, "-max-bytes", fmt.Sprint(len(data)))
	r := decodeReport(t, out, diagnostic, err)
	if !strings.Contains(r.Recent[0].Text, "café 🦊") {
		t.Fatal("UTF-8 not preserved")
	}
	for _, args := range [][]string{
		{"-max-bytes", fmt.Sprint(len(data) - 1)},
		{"-max-bytes", "0"}, {"-max-bytes", "-1"},
		{"-max-bytes", fmt.Sprint(maxDiaryBytes + 1)},
	} {
		out, diagnostic, err := invoke(t, data, args...)
		if err == nil || len(out) != 0 || diagnostic == "" {
			t.Fatalf("expected size refusal for %v", args)
		}
	}
	// A valid prefix at the cap must not hide a following byte.
	out, diagnostic, err = invoke(t, append(data, 'x'), "-max-bytes", fmt.Sprint(len(data)))
	if err == nil || len(out) != 0 || !strings.Contains(diagnostic, "exceeds max-bytes") {
		t.Fatal("truncated oversize input accepted")
	}
}

func TestCommandEntryCountLimitAndRecentClamp(t *testing.T) {
	diary := fixture(t, surface.NarratorDiaryMaxEntries)
	data := diary.Encode()
	out, diagnostic, err := invoke(t, data)
	r := decodeReport(t, out, diagnostic, err)
	if r.Entries != surface.NarratorDiaryMaxEntries || len(r.Recent) != surface.NarratorDiaryRecentEntries || r.ReplayBoundary.First != uint64(surface.NarratorDiaryMaxEntries-surface.NarratorDiaryRecentEntries) {
		t.Fatalf("entry/recent limit mismatch: %+v", r.ReplayBoundary)
	}
	first := bytes.SplitAfter(data, []byte("\n"))[0]
	out, diagnostic, err = invoke(t, append(data, first...))
	if err == nil || len(out) != 0 || !strings.Contains(diagnostic, "limit exceeded") {
		t.Fatal("entry count overflow accepted")
	}
}

func TestCommandEmptyRecentAndArgumentRefusals(t *testing.T) {
	out, diagnostic, err := invoke(t, nil)
	r := decodeReport(t, out, diagnostic, err)
	if r.Entries != 0 || r.HeadDigest != "" || len(r.Recent) != 0 || r.ReplayText != "" || r.ReplayBoundary.TextDigest != "a8c7f832281a39c5" {
		t.Fatalf("empty report: %+v", r)
	}
	out, diagnostic, err = invoke(t, fixture(t, 1).Encode(), "-recent", "0")
	r = decodeReport(t, out, diagnostic, err)
	if r.Entries != 1 || len(r.Recent) != 0 || r.ReplayBoundary.Count != 0 {
		t.Fatal("zero recent")
	}
	for _, args := range [][]string{{"-recent", "-1"}, {"-recent", "51"}, {"-recent", "x"}, {"unexpected"}, {"-unknown"}, {"-input", filepath.Join(t.TempDir(), "missing")}} {
		out, diagnostic, err := invoke(t, nil, args...)
		if err == nil || len(out) != 0 || diagnostic == "" {
			t.Fatalf("expected argument refusal for %v", args)
		}
	}
}

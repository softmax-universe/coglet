package main

import (
	"bytes"
	"context"
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"strings"
	"testing"
	"time"
)

var executable string

func TestMain(m *testing.M) {
	dir, err := os.MkdirTemp("", "box-export-tests-")
	if err != nil {
		os.Exit(1)
	}
	executable = filepath.Join(dir, "coglet-box-export")
	cmd := exec.Command("go", "build", "-o", executable, ".")
	if err := cmd.Run(); err != nil {
		os.RemoveAll(dir)
		os.Exit(1)
	}
	code := m.Run()
	os.RemoveAll(dir)
	os.Exit(code)
}

const fixture = `{"record_id":"example-1","width":100,"height":80,"coordinates":"top_left_half_open_integer_pixels","ground_truth":[0,0,10,10],"expected_binding":{"request_id":"private-request","question_id":"private-question"},"answer":{"status":"answered","rectangle":[0,0,5,10],"confidence_millionths":800000,"binding":{"request_id":"private-request","question_id":"private-question"}}}`

func row(t *testing.T) map[string]any {
	t.Helper()
	var r map[string]any
	if err := json.Unmarshal([]byte(fixture), &r); err != nil {
		t.Fatal("fixture decode failed")
	}
	return r
}
func encoded(t *testing.T, r any) string {
	t.Helper()
	b, err := json.Marshal(r)
	if err != nil {
		t.Fatal("fixture encode failed")
	}
	return string(b)
}
func command(t *testing.T, data string, args ...string) ([]byte, []byte, error) {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, executable, args...)
	cmd.Stdin = strings.NewReader(data)
	var out, stderr bytes.Buffer
	cmd.Stdout = &out
	cmd.Stderr = &stderr
	err := cmd.Run()
	return out.Bytes(), stderr.Bytes(), err
}
func accepted(t *testing.T, data string) []byte {
	t.Helper()
	out, stderr, err := command(t, data, "-")
	if err != nil || len(stderr) != 0 || len(out) == 0 {
		t.Fatal("export subprocess failed")
	}
	return out
}
func refused(t *testing.T, data string) {
	t.Helper()
	out, stderr, err := command(t, data, "-")
	exit, ok := err.(*exec.ExitError)
	if !ok || exit.ExitCode() != 2 || len(out) != 0 || string(stderr) != "coglet-box-export: invalid input or output\n" {
		t.Fatal("refusal was not atomic and private")
	}
}
func reporter(t *testing.T, data []byte, thresholds ...string) map[string]any {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	args := []string{"-B", "-m", "tools.offline", "decision", "box", "-", "--iou-threshold-millionths", "500000"}
	for _, v := range thresholds {
		args = append(args, "--confidence-threshold-millionths", v)
	}
	cmd := exec.CommandContext(ctx, "python3", args...)
	cmd.Dir = "../../../.."
	cmd.Stdin = bytes.NewReader(data)
	var out, stderr bytes.Buffer
	cmd.Stdout = &out
	cmd.Stderr = &stderr
	if err := cmd.Run(); err != nil || stderr.Len() != 0 {
		t.Fatal("existing Python reporter subprocess failed")
	}
	var report map[string]any
	if err := json.Unmarshal(out.Bytes(), &report); err != nil {
		t.Fatal("report decode failed")
	}
	return report
}
func fraction(n, d float64) map[string]any { return map[string]any{"numerator": n, "denominator": d} }

func TestExportFeedsExistingReporter(t *testing.T) {
	data := accepted(t, fixture+"\n")
	report := reporter(t, data, "800000", "900000")
	records := report["records"].([]any)
	if !reflect.DeepEqual(records[0].(map[string]any)["iou"], fraction(1, 2)) {
		t.Fatal("reporter IoU mismatch")
	}
	routing := report["routing"].([]any)
	if routing[0].(map[string]any)["selected"] != float64(1) || routing[1].(map[string]any)["selected"] != float64(0) {
		t.Fatal("confidence equality selection mismatch")
	}
	// Explicit file invocation reads but never changes caller data.
	path := filepath.Join(t.TempDir(), "recorded.jsonl")
	before := []byte(fixture + "\n")
	if err := os.WriteFile(path, before, 0600); err != nil {
		t.Fatal(err)
	}
	out, stderr, err := command(t, "", path)
	after, readErr := os.ReadFile(path)
	if err != nil || len(stderr) != 0 || readErr != nil || !bytes.Equal(before, after) || !bytes.Equal(data, out) {
		t.Fatal("regular-file export changed input or output")
	}
}

func TestExportKeepsConfidenceAndCoverage(t *testing.T) {
	var rows []string
	for i, confidence := range []int{0, 800000, 1000000} {
		r := row(t)
		r["record_id"] = string(rune('a' + i))
		r["answer"].(map[string]any)["confidence_millionths"] = confidence
		rows = append(rows, encoded(t, r))
	}
	for i, answer := range []any{nil, map[string]any{"status": "abstained"}} {
		r := row(t)
		r["record_id"] = string(rune('d' + i))
		r["answer"] = answer
		rows = append(rows, encoded(t, r))
	}
	data := accepted(t, strings.Join(rows, "\r\n"))
	var normalized []map[string]any
	for _, line := range bytes.Split(bytes.TrimSpace(data), []byte{'\n'}) {
		var r map[string]any
		if json.Unmarshal(line, &r) != nil {
			t.Fatal("decode failed")
		}
		normalized = append(normalized, r)
	}
	for i, want := range []float64{0, 800000, 1000000} {
		if normalized[i]["prediction"].(map[string]any)["confidence_millionths"] != want {
			t.Fatal("confidence changed")
		}
	}
	if normalized[3]["prediction"] != nil || !reflect.DeepEqual(normalized[4]["prediction"], map[string]any{"status": "abstained"}) {
		t.Fatal("explicit state lost")
	}
	report := reporter(t, data, "0", "800000")
	if !reflect.DeepEqual(report["summary"], map[string]any{"records": float64(5), "predicted": float64(3), "abstained": float64(1), "missing": float64(1)}) {
		t.Fatal("coverage denominator changed")
	}
	routing := report["routing"].([]any)
	if !reflect.DeepEqual(routing[0].(map[string]any)["coverage"], fraction(3, 5)) || !reflect.DeepEqual(routing[1].(map[string]any)["coverage"], fraction(2, 5)) {
		t.Fatal("coverage mismatch")
	}
}

func TestExportRejectsBindingAndGeometryErrors(t *testing.T) {
	mutations := []func(map[string]any){
		func(r map[string]any) { r["expected_binding"].(map[string]any)["request_id"] = "mismatch" },
		func(r map[string]any) {
			r["answer"].(map[string]any)["binding"].(map[string]any)["question_id"] = "mismatch"
		},
		func(r map[string]any) {
			r["expected_binding"].(map[string]any)["question_id"] = strings.Repeat("a", 1025)
		},
		func(r map[string]any) { r["coordinates"] = "normalized" },
		func(r map[string]any) { delete(r, "answer") },
		func(r map[string]any) { r["answer"] = map[string]any{} },
		func(r map[string]any) { r["answer"].(map[string]any)["rectangle"] = nil },
		func(r map[string]any) { r["answer"].(map[string]any)["confidence_millionths"] = nil },
	}
	for _, field := range []string{"ground_truth", "rectangle"} {
		for _, box := range []any{[]int{0, 0, 0, 10}, []int{5, 0, 4, 10}, []int{-1, 0, 5, 10}, []int{0, 0, 101, 10}, []int{0, 0, 5, 81}, []int{0, 0, 5}, []any{false, 0, 5, 10}} {
			f, b := field, box
			mutations = append(mutations, func(r map[string]any) {
				if f == "ground_truth" {
					r[f] = b
				} else {
					r["answer"].(map[string]any)[f] = b
				}
			})
		}
	}
	for _, c := range []any{-1, 1000001, true, "800000"} {
		c := c
		mutations = append(mutations, func(r map[string]any) { r["answer"].(map[string]any)["confidence_millionths"] = c })
	}
	for _, mutate := range mutations {
		r := row(t)
		mutate(r)
		refused(t, encoded(t, r))
	}
	// SDK empty bindings opt out of comparison; no correlation is invented.
	r := row(t)
	r["expected_binding"] = map[string]any{"request_id": "", "question_id": ""}
	accepted(t, encoded(t, r))
}

func TestExportExactReporterSchema(t *testing.T) {
	data := accepted(t, fixture)
	var r map[string]any
	if json.Unmarshal(bytes.TrimSpace(data), &r) != nil {
		t.Fatal("decode failed")
	}
	if _, ok := object(r, "record_id", "width", "height", "ground_truth", "prediction"); !ok {
		t.Fatal("reporter field set mismatch")
	}
	if _, ok := object(r["prediction"], "status", "box", "confidence_millionths"); !ok {
		t.Fatal("prediction field set mismatch")
	}
	for _, private := range []string{"private-request", "private-question", "binding", "coordinates", "answer"} {
		if bytes.Contains(data, []byte(private)) {
			t.Fatal("private input field leaked")
		}
	}
	if !bytes.Equal(data, accepted(t, fixture)) {
		t.Fatal("export is nondeterministic")
	}
}

func TestExportLateFailureIsAtomic(t *testing.T) {
	prefix := fixture + "\n"
	bad := []string{
		fixture, // duplicate record identity
		`{"record_id":"private-tail",`,
		strings.Replace(fixture, `"example-1"`, `"tail","record_id":"other"`, 1),
		strings.Replace(fixture, `"example-1"`, `"tail","extra":"PRIVATE"`, 1),
		strings.Replace(fixture, `"example-1"`, `"\ud800"`, 1),
		strings.Replace(fixture, `"example-1"`, `"\udc00"`, 1),
		strings.Replace(fixture, `"example-1"`, "\"\xff\"", 1),
		strings.Replace(fixture, `"example-1"`, `"   "`, 1),
		strings.Replace(fixture, `"example-1"`, `"\u0000"`, 1),
		strings.Replace(fixture, `"example-1"`, `"`+strings.Repeat("a", 129)+`"`, 1),
		strings.Replace(fixture, `"width":100`, `"width":2147483648`, 1),
		strings.Replace(fixture, `"width":100`, `"width":0`, 1),
		strings.Replace(fixture, `"width":100`, `"width":100.0`, 1),
		strings.Replace(fixture, `"width":100`, `"width":1e2`, 1),
		strings.Replace(fixture, `"width":100`, `"width":10000000000`, 1),
		strings.Replace(fixture, `"request_id":"private-request"`, `"request_id":"a","request_id":"b"`, 1),
		strings.Replace(fixture, `"status":"answered"`, `"status":"abstained"`, 1),
		strings.Repeat("[", maxDepth+2) + strings.Repeat("]", maxDepth+2),
		strings.Repeat(" ", maxLine), "", "null", "{} garbage", "\xef\xbb\xbf" + fixture,
	}
	for _, tail := range bad {
		refused(t, prefix+tail+"\n")
	}
	refused(t, "")
	refused(t, strings.Repeat(" ", maxInput+1))
	refused(t, strings.Repeat("\n", maxRecords+1))
	// Exact bounds, scalar escapes, CRLF and optional final LF are accepted.
	r := row(t)
	r["width"] = 2147483647
	r["height"] = 2147483647
	r["record_id"] = strings.Repeat("é", 128)
	accepted(t, encoded(t, r)+"\r\n")
	accepted(t, strings.Replace(fixture, `"example-1"`, `"\ud83d\ude00"`, 1))
	accepted(t, strings.Replace(fixture, `"example-1"`, `"�"`, 1))
	// Reader and argument boundaries have the same private diagnostic.
	for _, args := range [][]string{nil, {"--private"}, {t.TempDir()}, {"-", "private"}} {
		out, stderr, err := command(t, "", args...)
		if err == nil || len(out) != 0 || string(stderr) != "coglet-box-export: invalid input or output\n" {
			t.Fatal("argument/file refusal leaked")
		}
	}
}

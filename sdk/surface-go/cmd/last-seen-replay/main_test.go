package main

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"syscall"
	"testing"
	"time"
)

func obs(reader, thing string, state any, logical uint64) string {
	b, _ := json.Marshal(map[string]any{"reader": reader, "thing": thing, "state": state, "logical": logical})
	return string(b) + "\n"
}

var commandPath string

func TestMain(m *testing.M) {
	dir, err := os.MkdirTemp("", "last-seen-command-")
	if err != nil {
		panic(err)
	}
	commandPath = filepath.Join(dir, "last-seen-replay")
	build := exec.Command("go", "build", "-o", commandPath, ".")
	if b, err := build.CombinedOutput(); err != nil {
		panic(fmt.Sprintf("build: %v %s", err, b))
	}
	code := m.Run()
	_ = os.RemoveAll(dir)
	os.Exit(code)
}

func commandData(t *testing.T, data string) ([]byte, []byte, error) {
	t.Helper()
	path := filepath.Join(t.TempDir(), "recording.jsonl")
	if err := os.WriteFile(path, []byte(data), 0600); err != nil {
		t.Fatal(err)
	}
	cmd := exec.Command(commandPath, path)
	var out, diagnostic bytes.Buffer
	cmd.Stdout, cmd.Stderr = &out, &diagnostic
	err := cmd.Run()
	return out.Bytes(), diagnostic.Bytes(), err
}

func decode(t *testing.T, data string) report {
	t.Helper()
	b, diagnostic, err := commandData(t, data)
	if err != nil || len(diagnostic) != 0 {
		t.Fatalf("command: %v %s", err, diagnostic)
	}
	var r report
	if err := json.Unmarshal(b, &r); err != nil {
		t.Fatal(err)
	}
	return r
}
func refuse(t *testing.T, data string) {
	t.Helper()
	b, diagnostic, err := commandData(t, data)
	if err == nil || len(b) != 0 || len(diagnostic) == 0 {
		t.Fatalf("expected atomic refusal, got %d bytes, %v, %s", len(b), err, diagnostic)
	}
}
func TestOnceOnlyAndIsolation(t *testing.T) {
	data := obs("a", "chest", "full", 0) + obs("a", "chest", "full", 0) + obs("b", "chest", "other", 1) + obs("a", "chest", "empty", 1) + obs("a", "chest", "empty", 1) + obs("a", "chest", nil, 2) + obs("a", "chest", nil, 2) + obs("a", "chest", "returned", 2)
	r := decode(t, data)
	if len(r.Diffs) != 2 || r.Diffs[0].Record != 4 || r.Diffs[1].Record != 6 {
		t.Fatalf("diffs: %+v", r.Diffs)
	}
	d := r.Diffs[0]
	if d.Reader != "a" || d.Thing != "chest" || d.Was != "full" || d.Now == nil || *d.Now != "empty" || d.Logical != 1 || d.Report != "chest was full when you last saw it. Now it is empty." {
		t.Fatalf("change: %+v", d)
	}
	if r.Diffs[1].Now != nil || r.Diffs[1].Was != "empty" || r.Diffs[1].Report != "chest was empty when you last saw it. Now it is gone." {
		t.Fatal(r.Diffs[1])
	}
	if r.Logical != 2 || len(r.Rows) != 2 || r.Rows[0] != (row{"a", "chest", "returned"}) || r.Rows[1] != (row{"b", "chest", "other"}) {
		t.Fatal(r)
	}
	for i := 0; i < 10; i++ {
		b, err := replay(strings.NewReader(data))
		if err != nil {
			t.Fatal(err)
		}
		c, _ := replay(strings.NewReader(data))
		if !bytes.Equal(b, c) {
			t.Fatal("nondeterministic")
		}
	}
}
func TestSilentAndClock(t *testing.T) {
	r := decode(t, obs("a", "x", nil, 9)+obs("a", "x", "", 9)+obs("a", "x", "", 9))
	if len(r.Diffs) != 0 || r.Logical != 9 || len(r.Rows) != 1 || r.Rows[0].State != "" {
		t.Fatal(r)
	}
	// Clock is global, including unknown absence, not per-reader or strict.
	refuse(t, obs("a", "x", nil, 9)+obs("b", "y", "yes", 8))
	r = decode(t, obs("a", "x", "", ^uint64(0))+obs("a", "x", "next", ^uint64(0)))
	if len(r.Diffs) != 1 || r.Logical != ^uint64(0) {
		t.Fatal(r)
	}
}
func TestAdversarial(t *testing.T) {
	valid := `{"reader":"a","thing":"x","state":"s","logical":0}`
	cases := []string{"", "\n", valid, valid + "\n\n", "[]\n", "null\n", "{}\n", valid + " {}\n", valid[:len(valid)-1] + "\n", "\xef\xbb\xbf" + valid + "\n", strings.Replace(valid, "\"s\"", "\"\xff\"", 1) + "\n"}
	for _, replacement := range []string{`"logical":null`, `"logical":-1`, `"logical":1.0`, `"logical":1e0`, `"logical":"0"`, `"logical":true`, `"logical":18446744073709551616`} {
		cases = append(cases, strings.Replace(valid, `"logical":0`, replacement, 1)+"\n")
	}
	for _, field := range []string{"reader", "thing", "state"} {
		for _, value := range []string{`1`, `true`, `[]`, `{}`, `"\ud800"`, `"\udc00"`, `"\ud800\u0041"`} {
			start := `"` + field + `":"`
			pos := strings.Index(valid, start)
			end := strings.Index(valid[pos+len(start):], `"`) + pos + len(start) + 1
			cases = append(cases, valid[:pos]+`"`+field+`":`+value+valid[end:]+"\n")
		}
	}
	cases = append(cases, strings.Replace(valid, `"reader":"a"`, `"reader":null`, 1)+"\n", strings.Replace(valid, `"thing":"x"`, `"thing":null`, 1)+"\n")
	for _, extra := range []string{`,"unknown":0`, `,"Reader":"a"`, `,"reader":"b"`, `,"\u0072eader":"b"`} {
		cases = append(cases, valid[:len(valid)-1]+extra+"}\n")
	}
	for _, field := range []string{"reader", "thing", "state", "logical"} {
		var obj map[string]any
		_ = json.Unmarshal([]byte(valid), &obj)
		delete(obj, field)
		b, _ := json.Marshal(obj)
		cases = append(cases, string(b)+"\n")
	}
	for i, c := range cases {
		t.Run(fmt.Sprint(i), func(t *testing.T) {
			refuse(t, c)
			if c != "" {
				refuse(t, obs("a", "x", "first", 0)+obs("a", "x", "changed", 0)+c)
			}
		})
	}
	for _, id := range []string{"", strings.Repeat("x", 129), "a\n", "\u007f", "\u0085"} {
		refuse(t, obs(id, "x", "ok", 0))
		refuse(t, obs("a", id, "ok", 0))
	}
	refuse(t, obs("a", "x", strings.Repeat("x", 2049), 0))
	r := decode(t, obs(strings.Repeat("a", 128), strings.Repeat("b", 128), strings.Repeat("x", 2048), 0))
	if len(r.Rows) != 1 {
		t.Fatal(r)
	}
	r = decode(t, "{\"reader\":\"a\",\"thing\":\"\\ud83d\\ude00\",\"state\":\"\\\\ud800\",\"logical\":0}\n")
	if r.Rows[0].Thing != "😀" || r.Rows[0].State != `\ud800` {
		t.Fatal(r)
	}
}
func TestLimits(t *testing.T) {
	base := obs("a", "x", nil, 0)
	decode(t, strings.Repeat(base, maxRecords))
	refuse(t, strings.Repeat(base, maxRecords+1))
	// The line byte bound includes CR (if present), not its final LF.
	line := strings.TrimSuffix(base, "\n")
	decode(t, line+strings.Repeat(" ", maxLine-len(line))+"\n")
	refuse(t, line+strings.Repeat(" ", maxLine-len(line)+1)+"\n")
	// Fill legal JSON whitespace to hit exactly the file byte limit.
	var input strings.Builder
	input.WriteString(base)
	for input.Len() < maxInput {
		n := maxInput - input.Len()
		if n > maxLine+1 {
			n = maxLine + 1
		}
		if n < len(base) {
			t.Fatal("bad test padding")
		}
		input.WriteString(strings.TrimSuffix(base, "\n"))
		input.WriteString(strings.Repeat(" ", n-len(base)))
		input.WriteByte('\n')
	}
	decode(t, input.String())
	refuse(t, input.String()+"\n")
	var rows strings.Builder
	for i := 0; i < 4096; i++ {
		rows.WriteString(obs("a", fmt.Sprint(i), "", 0))
	}
	r := decode(t, rows.String())
	if len(r.Rows) != 4096 {
		t.Fatal(len(r.Rows))
	}
	refuse(t, rows.String()+obs("b", "overflow", "", 0))
	r = decode(t, rows.String()+obs("a", "0", nil, 0)+obs("b", "replacement", "", 0))
	if len(r.Rows) != 4096 {
		t.Fatal(len(r.Rows))
	}
	// HTML-sensitive characters expand in encoding/json; SDK Render repeats
	// both states. Stay inside input bounds but exceed the output byte bound.
	var large strings.Builder
	for i := 0; i < 3000; i++ {
		fmt.Fprintf(&large, "{\"reader\":\"a\",\"thing\":\"x\",\"state\":\"%s\",\"logical\":0}\n", strings.Repeat(string("<>"[i%2]), 1000))
	}
	if large.Len() > maxInput {
		t.Fatal("test exceeds input")
	}
	b, err := replay(strings.NewReader(large.String()))
	if err == nil || !strings.Contains(err.Error(), "output exceeds") || len(b) != 0 {
		t.Fatalf("output limit: %d, %v", len(b), err)
	}
}

type failingReader struct{}

func (failingReader) Read([]byte) (int, error) { return 0, fmt.Errorf("read failure") }
func TestIO(t *testing.T) {
	if b, e := replay(failingReader{}); e == nil || len(b) != 0 {
		t.Fatal("read failure not refused")
	}
	dir := t.TempDir()
	path := filepath.Join(dir, "input.jsonl")
	for _, args := range [][]string{nil, {path, path}, {dir}, {path}} {
		var out bytes.Buffer
		if err := run(args, &out); err == nil || out.Len() != 0 {
			t.Fatal(args, err)
		}
	}
	if err := os.WriteFile(path, []byte(obs("a", "x", "s", 0)), 0600); err != nil {
		t.Fatal(err)
	}
	var out bytes.Buffer
	if err := run([]string{path}, &out); err != nil {
		t.Fatal(err)
	}
	if err := os.Truncate(path, maxInput+1); err != nil {
		t.Fatal(err)
	}
	out.Reset()
	if err := run([]string{path}, &out); err == nil || out.Len() != 0 {
		t.Fatal("oversize file", err)
	}
}
func TestFIFORefusal(t *testing.T) {
	path := filepath.Join(t.TempDir(), "pipe")
	if err := syscall.Mkfifo(path, 0600); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, commandPath, path)
	var out, diagnostic bytes.Buffer
	cmd.Stdout, cmd.Stderr = &out, &diagnostic
	err := cmd.Run()
	if ctx.Err() != nil || err == nil || out.Len() != 0 || diagnostic.Len() == 0 {
		t.Fatalf("FIFO refusal: timeout=%v err=%v stdout=%q stderr=%q", ctx.Err(), err, out.String(), diagnostic.String())
	}
}

func TestCommand(t *testing.T) {
	exe := commandPath
	invoke := func(args ...string) ([]byte, []byte, error) {
		cmd := exec.Command(exe, args...)
		var stdout, stderr bytes.Buffer
		cmd.Stdout = &stdout
		cmd.Stderr = &stderr
		err := cmd.Run()
		return stdout.Bytes(), stderr.Bytes(), err
	}
	first, stderr, err := invoke("example.jsonl")
	if err != nil || len(stderr) != 0 {
		t.Fatalf("%v %s", err, stderr)
	}
	second, _, err := invoke("example.jsonl")
	if err != nil || !bytes.Equal(first, second) {
		t.Fatal("command replay differs")
	}
	var r report
	if err := json.Unmarshal(first, &r); err != nil || len(r.Diffs) != 2 {
		t.Fatalf("fixture: %s %v", first, err)
	}
	bad := filepath.Join(t.TempDir(), "bad.jsonl")
	if err := os.WriteFile(bad, []byte(obs("a", "x", "s", 1)+obs("a", "x", "t", 1)+"{}\n"), 0600); err != nil {
		t.Fatal(err)
	}
	for _, args := range [][]string{nil, {bad}, {"missing"}, {"example.jsonl", "extra"}} {
		b, e, err := invoke(args...)
		if err == nil || len(b) != 0 || len(e) == 0 {
			t.Fatalf("failure: %q %q %v", b, e, err)
		}
	}
}

var _ io.Reader = failingReader{}

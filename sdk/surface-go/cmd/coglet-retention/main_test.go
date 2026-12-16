package main

import (
	"bytes"
	"encoding/json"
	"fmt"
	"math"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

var binary string

func TestMain(m *testing.M) {
	dir, err := os.MkdirTemp("", "retention-command-")
	if err != nil {
		panic(err)
	}
	binary = filepath.Join(dir, "coglet-retention")
	b, err := exec.Command("go", "build", "-o", binary, ".").CombinedOutput()
	if err != nil {
		panic(string(b))
	}
	code := m.Run()
	os.RemoveAll(dir)
	os.Exit(code)
}
func command(t *testing.T, input []byte, success bool) []byte {
	t.Helper()
	p := filepath.Join(t.TempDir(), "records.jsonl")
	if e := os.WriteFile(p, input, 0600); e != nil {
		t.Fatal(e)
	}
	cmd := exec.Command(binary, "--input", p)
	var out, errout bytes.Buffer
	cmd.Stdout = &out
	cmd.Stderr = &errout
	e := cmd.Run()
	after, _ := os.ReadFile(p)
	if !bytes.Equal(input, after) {
		t.Fatal("source changed")
	}
	if success {
		if e != nil || errout.Len() != 0 {
			t.Fatalf("command: %v %s", e, errout.String())
		}
		if !json.Valid(out.Bytes()) {
			t.Fatalf("not JSON: %s", out.Bytes())
		}
	} else if e == nil || out.Len() != 0 || errout.String() != "coglet-retention: invalid input or output\n" {
		t.Fatalf("refusal: %v stdout %q stderr %q", e, out.String(), errout.String())
	}
	return out.Bytes()
}
func decode(t *testing.T, b []byte) report {
	t.Helper()
	var r report
	if e := json.Unmarshal(b, &r); e != nil {
		t.Fatal(e)
	}
	return r
}
func TestRunnableFixtureReplay(t *testing.T) {
	b, e := os.ReadFile("testdata/initialize.jsonl")
	if e != nil {
		t.Fatal(e)
	}
	a := command(t, b, true)
	if !bytes.Equal(a, command(t, b, true)) {
		t.Fatal("replay differs")
	}
	r := decode(t, a)
	if fmt.Sprint(r.Dropped) != "[episode]" || fmt.Sprint(r.Retained) != "[fact promise]" || *r.Chances[2].Retention != 1 {
		t.Fatalf("%+v", r)
	}
	seeds := []surface.RetentionSeed{{ID: "episode", Kind: surface.RetentionEpisode, Weight: 1}, {ID: "fact", Kind: surface.RetentionFact, Weight: 1}, {ID: "promise", Kind: surface.RetentionEpisode, Weight: 1, Pinned: true}}
	records, e := surface.InitializeRetention(seeds, 0)
	if e != nil {
		t.Fatal(e)
	}
	for i, x := range records {
		v, _ := surface.RetentionDecay(100, x.Stability)
		if x.Pinned {
			v = 1
		}
		if v != *r.Chances[i].Retention {
			t.Fatal("not SDK chance")
		}
	}
}
func sweep(now string, limit int, rows ...string) []byte {
	return []byte(fmt.Sprintf("{\"mode\":\"sweep\",\"at\":0,\"now\":%s,\"limit\":%d}\n%s\n", now, limit, strings.Join(rows, "\n")))
}
func row(id, last, stability string, pin bool) string {
	return fmt.Sprintf(`{"id":%q,"last_used":%s,"stability":%s,"pinned":%t}`, id, last, stability, pin)
}
func TestSweepBoundaryOrderingAndLimits(t *testing.T) {
	// Use the SDK's floating-point equality fixture: t=81, s=19/15.
	rows := []string{row("z", "0", "1", false), row("edge", "0", "1.2666666666666666", false), row("a", "0", "1", false), row("pin", "0", "1", true)}
	for _, limit := range []int{0, 1, 2, maxRows} {
		r := decode(t, command(t, sweep("81", limit, rows...), true))
		want := "[]"
		if limit == 1 {
			want = "[a]"
		} else if limit > 1 {
			want = "[a z]"
		}
		if fmt.Sprint(r.Dropped) != want || *r.Chances[1].Retention != .25 || *r.Chances[3].Retention != 1 {
			t.Fatalf("%+v", r)
		}
	}
	r := decode(t, command(t, sweep("81", 1, rows[2], rows[1], rows[0], rows[3]), true))
	if fmt.Sprint(r.Dropped) != "[a]" || r.Chances[0].ID != "a" || fmt.Sprint(r.Retained) != "[edge z pin]" {
		t.Fatalf("%+v", r)
	}
	command(t, sweep("1", 0, row("stale", "2", "1", true)), false)
}
func TestExactChanceAndExtremes(t *testing.T) {
	const header = "{\"mode\":\"chance\",\"at\":0,\"now\":0,\"limit\":0}\n"
	for _, x := range [][2]uint64{{0, 0}, {math.MaxUint64, 0}, {math.MaxUint64, math.MaxUint64}, {1215, 19}} {
		for _, p := range []bool{false, true} {
			b := []byte(header + fmt.Sprintf("{\"id\":\"x\",\"elapsed_ms\":%d,\"stability_ms\":%d,\"pinned\":%t}\n", x[0], x[1], p))
			r := decode(t, command(t, b, true))
			want := surface.RecallChancePPM(x[0], x[1])
			if p {
				want = surface.RecallPPM
			}
			if *r.Chances[0].PPM != want || len(r.Dropped) != 0 || len(r.Retained) != 0 {
				t.Fatal(r)
			}
		}
	}
	command(t, sweep("1.7976931348623157e308", 0, row("x", "0", "5e-324", false)), false)
	command(t, sweep("5e-324", 0, row("x", "0", "5e-324", false)), true)
	for _, weight := range []string{"0", "-1", "1e309", "1.7976931348623157e308"} {
		command(t, []byte("{\"mode\":\"initialize\",\"at\":0,\"now\":0,\"limit\":0}\n{\"id\":\"x\",\"kind\":\"fact\",\"weight\":"+weight+",\"pinned\":false}\n"), false)
	}
}
func TestStrictRefusals(t *testing.T) {
	good := sweep("1", 0, row("x", "0", "1", false))
	for name, b := range map[string][]byte{
		"empty": nil, "truncated": good[:len(good)-3], "extra": append(append([]byte{}, good...), []byte("{}\n")...),
		"unknown":           bytes.Replace(good, []byte(`"stability":1`), []byte(`"surprise":1`), 1),
		"null":              bytes.Replace(good, []byte(`"stability":1`), []byte(`"stability":null`), 1),
		"type":              bytes.Replace(good, []byte(`"pinned":false`), []byte(`"pinned":0`), 1),
		"duplicate":         bytes.Replace(good, []byte(`"id":"x"`), []byte(`"id":"x","id":"y"`), 1),
		"escaped-duplicate": bytes.Replace(good, []byte(`"id":"x"`), []byte(`"id":"x","\u0069d":"y"`), 1),
		"case":              bytes.Replace(good, []byte(`"id"`), []byte(`"ID"`), 1),
		"utf8":              bytes.Replace(good, []byte(`"x"`), []byte{'"', 255, '"'}, 1),
		"surrogate":         bytes.Replace(good, []byte(`"x"`), []byte(`"\ud800"`), 1),
		"array":             bytes.Replace(good, []byte(`"stability":1`), []byte(`"stability":[]`), 1),
		"blank":             append(append([]byte{}, good...), '\n'),
		"negative":          sweep("-1", 0), "regressed-header": []byte("{\"mode\":\"sweep\",\"at\":2,\"now\":1,\"limit\":0}\n"),
		"limit": sweep("1", maxRows+1), "zero-stability": sweep("1", 0, row("x", "0", "0", false)),
		"duplicate-id": sweep("1", 0, row("x", "0", "1", false), row("x", "0", "1", false)),
	} {
		t.Run(name, func(t *testing.T) { command(t, b, false) })
	}
	for _, n := range []string{"1.0", "1e0", "-1", "18446744073709551616", "\"1\""} {
		command(t, []byte("{\"mode\":\"chance\",\"at\":0,\"now\":0,\"limit\":0}\n{\"id\":\"x\",\"elapsed_ms\":"+n+",\"stability_ms\":1,\"pinned\":false}"), false)
	}
	command(t, bytes.TrimSuffix(good, []byte("\n")), true)
}
func TestResourceBoundaries(t *testing.T) {
	header := []byte("{\"mode\":\"sweep\",\"at\":0,\"now\":1,\"limit\":0}")
	padded := append(append([]byte{}, header...), bytes.Repeat([]byte(" "), maxLine-len(header))...)
	command(t, append(padded, '\n'), true)
	command(t, append(append([]byte{}, padded...), ' ', '\n'), false)
	var rows []string
	for i := 0; i < maxRows; i++ {
		rows = append(rows, row(fmt.Sprintf("r%d", i), "0", "1", false))
	}
	command(t, sweep("1", 0, rows...), true)
	command(t, sweep("1", 0, append(rows, row("extra", "0", "1", false))...), false)
	// Valid whitespace-only padding keeps every line within line bound and total
	// exactly maxInput; one extra byte must refuse, before success output.
	b := append(append([]byte{}, header...), '\n')
	// Use long valid record lines to reach the total cap without blank lines.
	rows = nil
	remaining := maxInput - len(b)
	for i := 0; remaining > 0; i++ {
		n := maxLine + 1
		if remaining < n {
			n = remaining
		}
		if remaining-n > 0 && remaining-n < 100 {
			n -= 100
		}
		s := row(fmt.Sprintf("r%d", i), "0", "1", false)
		if n < len(s)+1 {
			t.Fatal("padding logic")
		}
		b = append(b, []byte(s+strings.Repeat(" ", n-len(s)-1)+"\n")...)
		remaining -= n
	}
	command(t, b, true)
	command(t, append(b, ' '), false)
	// Maximum escaped IDs fit the statically prebounded output.
	rows = nil
	for i := 0; i < maxRows; i++ {
		rows = append(rows, row(fmt.Sprintf("%04d%s", i, strings.Repeat("\u2028", 40)), "0", "1", false))
	}
	command(t, sweep("1", 0, rows...), true)
}

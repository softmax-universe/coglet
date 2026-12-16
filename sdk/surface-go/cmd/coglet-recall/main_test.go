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

var executable string

// Every behavioral assertion invokes the actual compiled main, with pipes and
// exit status, not just run/decoder helpers. go run is exercised separately.
func TestMain(m *testing.M) {
	dir, err := os.MkdirTemp("", "coglet-recall-test-")
	if err != nil {
		panic(err)
	}
	executable = filepath.Join(dir, "coglet-recall")
	build := exec.Command("go", "build", "-o", executable, ".")
	if b, err := build.CombinedOutput(); err != nil {
		panic(string(b))
	}
	code := m.Run()
	os.RemoveAll(dir)
	os.Exit(code)
}
func invoke(t *testing.T, data []byte, good bool) []byte {
	t.Helper()
	c := exec.Command(executable)
	c.Stdin = bytes.NewReader(data)
	var out, diagnostic bytes.Buffer
	c.Stdout = &out
	c.Stderr = &diagnostic
	err := c.Run()
	if good {
		if err != nil || diagnostic.Len() != 0 {
			t.Fatalf("command failed: %v %s", err, diagnostic.Bytes())
		}
	} else {
		if err == nil || out.Len() != 0 || diagnostic.String() != "coglet-recall: invalid input or output\n" {
			t.Fatalf("refusal: err=%v stdout=%q stderr=%q", err, out.Bytes(), diagnostic.Bytes())
		}
	}
	return out.Bytes()
}
func fixture(t *testing.T) []byte {
	t.Helper()
	b, err := os.ReadFile("testdata/synthetic.jsonl")
	if err != nil {
		t.Fatal(err)
	}
	return b
}
func encode(h header, rs []record, vs []vector) []byte {
	var b bytes.Buffer
	e := json.NewEncoder(&b)
	e.Encode(h)
	for _, r := range rs {
		e.Encode(r)
	}
	for _, v := range vs {
		e.Encode(v)
	}
	return b.Bytes()
}
func base() (header, []record, []vector) {
	return header{"query", "synthetic test", 0, "kitten", []string{}, 7, 8, 1000, "q", 300000},
		[]record{{"record", "cat", "warm mat", []string{}, 1000, true, 0, 0}},
		[]vector{{"vector", "cat", []int16{1000, 100, 0}}, {"vector", "q", []int16{1000, 150, 0}}}
}
func decode(t *testing.T, b []byte) result {
	t.Helper()
	var r result
	if err := json.Unmarshal(b, &r); err != nil {
		t.Fatal(err)
	}
	return r
}
func TestRunnableReplay(t *testing.T) {
	b := fixture(t)
	first := invoke(t, b, true)
	for i := 0; i < 3; i++ {
		if got := invoke(t, b, true); !bytes.Equal(first, got) {
			t.Fatal("replay changed bytes")
		}
	}
	got := decode(t, first)
	if len(got.Hits) != 1 || got.Hits[0].ID != "cat" || got.Hits[0].Score != 2994 || got.Hits[0].Text != "the cat sat on the warm mat" || got.Provenance != "synthetic fixture; vectors authored for offline test, not provider output" || got.NowMS != 0 {
		t.Fatal(got)
	}
	c := exec.Command("go", "run", ".")
	c.Stdin = bytes.NewReader(b)
	if out, err := c.CombinedOutput(); err != nil || !bytes.Equal(first, out) {
		t.Fatalf("go run: %v %s", err, out)
	}
}
func TestRunnableSemantics(t *testing.T) {
	h, rs, vs := base()
	// SDK is the only oracle/selector, while explicit score checks protect the
	// command plumbing, including embedding-only relevance and literal output.
	for _, tc := range []struct {
		name   string
		mutate func(*header, *[]record, *[]vector)
	}{
		{"embedding only", func(*header, *[]record, *[]vector) {}},
		{"baseline equality", func(h *header, r *[]record, v *[]vector) {
			h.Baseline = 600000
			(*v)[0].Vector = []int16{3, 4}
			(*v)[1].Vector = []int16{1, 0}
		}},
		{"negative", func(h *header, r *[]record, v *[]vector) { (*v)[0].Vector = []int16{-1}; (*v)[1].Vector = []int16{1} }},
		{"missing record vector", func(h *header, r *[]record, v *[]vector) { *v = (*v)[1:] }},
		{"pinned and decayed", func(h *header, r *[]record, v *[]vector) {
			h.NowMS = ^uint64(0)
			*r = append(*r, record{"record", "gone", "kitten", []string{}, 1000, false, 0, 1})
		}},
		{"lexical tags and weight", func(h *header, r *[]record, v *[]vector) {
			h.Text = "warm"
			h.Tags = []string{"home"}
			(*r)[0].Tags = []string{"home"}
			(*r)[0].Weight = 2000
		}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			h, rs, vs := base()
			tc.mutate(&h, &rs, &vs)
			got := decode(t, invoke(t, encode(h, rs, vs), true))
			sr := []surface.RecallRecord{}
			for _, r := range rs {
				sr = append(sr, surface.RecallRecord{ID: r.ID, Text: r.Text, Tags: r.Tags, WeightPermille: r.Weight, Pinned: r.Pinned, LastUsedMS: r.LastUsed, StabilityMS: r.Stability})
			}
			sv := []surface.RecordedRecallVector{}
			for _, v := range vs {
				sv = append(sv, surface.RecordedRecallVector{Key: v.Key, Vector: v.Vector})
			}
			want, err := surface.SelectEmbeddingRecall(sr, surface.EmbeddingRecallQuery{RecallQuery: surface.RecallQuery{Text: h.Text, Tags: h.Tags, Seed: h.Seed, Limit: h.Limit, ForgetfulnessPermille: h.Forgetfulness}, QueryKey: h.QueryKey, BaselinePPM: h.Baseline}, sv, h.NowMS)
			if err != nil || len(got.Hits) != len(want) {
				t.Fatal(got, want, err)
			}
			for i, w := range want {
				if got.Hits[i] != (hit{w.ID, w.Score, w.Text, w.ChancePPM}) {
					t.Fatal(got, want)
				}
			}
			if (tc.name == "baseline equality" || tc.name == "negative" || tc.name == "missing record vector") && len(got.Hits) != 0 {
				t.Fatal(got)
			}
			if tc.name == "pinned and decayed" && (len(got.Hits) != 1 || got.Hits[0].ID != "cat") {
				t.Fatal(got)
			}
		})
	}
	rs = []record{}
	vs = []vector{{"vector", "q", []int16{1}}}
	h.Text = "same"
	for _, id := range []string{"é", "z", "a", "A"} {
		rs = append(rs, record{"record", id, "same", []string{}, 1000, true, 0, 0})
	}
	first := invoke(t, encode(h, rs, vs), true)
	ids := []string{}
	for _, x := range decode(t, first).Hits {
		ids = append(ids, x.ID)
	}
	if !reflect.DeepEqual(ids, []string{"A", "a", "z", "é"}) {
		t.Fatal(ids)
	}
	for i, j := 0, len(rs)-1; i < j; i, j = i+1, j-1 {
		rs[i], rs[j] = rs[j], rs[i]
	}
	if !bytes.Equal(first, invoke(t, encode(h, rs, vs), true)) {
		t.Fatal("record reorder")
	}
	h, rs, vs = base()
	rs = append(rs, record{"record", "dog", "kitten", []string{}, 1000, false, 0, 86400000})
	h.NowMS = 864000000
	vs = append(vs, vector{"vector", "unused", []int16{1}})
	for seed := uint64(0); seed < 8; seed++ {
		h.Seed = seed
		first = invoke(t, encode(h, rs, vs), true)
		rs[0], rs[1] = rs[1], rs[0]
		vs[0], vs[2] = vs[2], vs[0]
		if !bytes.Equal(first, invoke(t, encode(h, rs, vs), true)) {
			t.Fatal("seed/input reorder")
		}
	}
}
func TestRunnableRefusals(t *testing.T) {
	b := fixture(t)
	for name, data := range map[string][]byte{
		"empty": nil, "truncated": b[:len(b)-1], "malformed": []byte("{\n"),
		"null":              bytes.Replace(b, []byte(`"tags":[]`), []byte(`"tags":null`), 1),
		"unknown":           bytes.Replace(b, []byte(`"seed":7`), []byte(`"seed":7,"extra":0`), 1),
		"case":              bytes.Replace(b, []byte(`"seed":7`), []byte(`"Seed":7`), 1),
		"duplicate":         bytes.Replace(b, []byte(`"seed":7`), []byte(`"seed":7,"se\u0065d":8`), 1),
		"missing":           bytes.Replace(b, []byte(`"seed":7,`), nil, 1),
		"negative unsigned": bytes.Replace(b, []byte(`"seed":7`), []byte(`"seed":-1`), 1),
		"float":             bytes.Replace(b, []byte(`"seed":7`), []byte(`"seed":7.0`), 1),
		"exponent":          bytes.Replace(b, []byte(`"seed":7`), []byte(`"seed":7e0`), 1),
		"overflow":          bytes.Replace(b, []byte(`"seed":7`), []byte(`"seed":18446744073709551616`), 1),
		"wrong bool":        bytes.Replace(b, []byte(`"pinned":true`), []byte(`"pinned":1`), 1),
		"utf8":              append(append([]byte{}, b...), 0xff, '\n'),
		"surrogate":         bytes.Replace(b, []byte(`"kitten"`), []byte(`"\ud800"`), 1),
		"trailing":          append(append([]byte{}, b...), []byte("{}\n")...),
		"line too long":     append(bytes.Repeat([]byte(" "), maxLineBytes), '\n'),
		"blank":             append(append([]byte{}, b...), '\n'),
	} {
		t.Run(name, func(t *testing.T) { invoke(t, data, false) })
	}
	for name, mutate := range map[string]func(*header, *[]record, *[]vector){
		"missing query vector": func(h *header, r *[]record, v *[]vector) { *v = (*v)[:1] },
		"unused invalid":       func(h *header, r *[]record, v *[]vector) { *v = append(*v, vector{"vector", "unused", []int16{}}) },
		"duplicate vector":     func(h *header, r *[]record, v *[]vector) { *v = append(*v, (*v)[0]) },
		"duplicate record":     func(h *header, r *[]record, v *[]vector) { *r = append(*r, (*r)[0]) },
		"future pinned":        func(h *header, r *[]record, v *[]vector) { (*r)[0].LastUsed = 1 },
		"limit":                func(h *header, r *[]record, v *[]vector) { h.Limit = 9 },
		"baseline":             func(h *header, r *[]record, v *[]vector) { h.Baseline = 1000000 },
		"forgetfulness":        func(h *header, r *[]record, v *[]vector) { h.Forgetfulness = 1000001 },
		"weight":               func(h *header, r *[]record, v *[]vector) { (*r)[0].Weight = 0 },
		"dimensions":           func(h *header, r *[]record, v *[]vector) { (*v)[0].Vector = make([]int16, 65) },
		"provenance":           func(h *header, r *[]record, v *[]vector) { h.Provenance = "" },
		"tags":                 func(h *header, r *[]record, v *[]vector) { h.Tags = make([]string, 9) },
		"id":                   func(h *header, r *[]record, v *[]vector) { (*r)[0].ID = strings.Repeat("x", 129) },
		"text":                 func(h *header, r *[]record, v *[]vector) { (*r)[0].Text = strings.Repeat("x", 2049) },
	} {
		for _, limit := range []int{0, 8} {
			t.Run(fmt.Sprintf("%s/%d", name, limit), func(t *testing.T) {
				h, r, v := base()
				h.Limit = limit
				mutate(&h, &r, &v)
				invoke(t, encode(h, r, v), false)
			})
		}
	}
	invoke(t, bytes.Replace(b, []byte("[1000,100,0]"), []byte("[32768]"), 1), false)
}
func TestRunnableBoundaries(t *testing.T) {
	h, r, v := base()
	h.Limit = 0
	h.Seed = ^uint64(0)
	h.NowMS = ^uint64(0)
	h.Forgetfulness = 1000000
	h.Baseline = 999999
	h.Provenance = strings.Repeat("x", 256)
	r[0].ID = strings.Repeat("r", 128)
	r[0].Text = strings.Repeat("x", 2048)
	r[0].Weight = 100000
	r[0].Stability = ^uint64(0)
	h.Text = strings.Repeat("q", 4096)
	v[0].Vector = make([]int16, 64)
	v[0].Vector[0] = -32768
	v[0].Vector[1] = 32767
	invoke(t, encode(h, r, v), true)
	h, r, v = base()
	rows := []record{}
	vectors := []vector{}
	for i := 0; i < surface.MaxRecallRecords; i++ {
		x := r[0]
		x.ID = fmt.Sprint("r", i)
		rows = append(rows, x)
	}
	for i := 0; i < surface.MaxRecallVectors; i++ {
		vectors = append(vectors, vector{"vector", fmt.Sprint("v", i), []int16{1}})
	}
	vectors[0].Key = "q"
	b := encode(h, rows, vectors)
	invoke(t, b, true)
	invoke(t, encode(h, append(rows, r[0]), vectors), false)
	invoke(t, encode(h, rows, append(vectors, v[0])), false)
	// Exact inclusive LF line and total byte bounds, using legal whitespace.
	lines := bytes.SplitAfter(b, []byte("\n"))
	lines = lines[:len(lines)-1]
	pad := func(target int) []byte {
		var out bytes.Buffer
		left := target - len(b)
		for _, line := range lines {
			n := maxLineBytes - len(line)
			if n > left {
				n = left
			}
			out.Write(bytes.Repeat([]byte(" "), n))
			out.Write(line)
			left -= n
		}
		if left != 0 {
			t.Fatal("padding capacity")
		}
		return out.Bytes()
	}
	invoke(t, pad(maxInputBytes), true)
	invoke(t, pad(maxInputBytes+1), false)
	small := fixture(t)
	idx := bytes.IndexByte(small, '\n')
	line := append(bytes.Repeat([]byte(" "), maxLineBytes-idx-1), small[:idx+1]...)
	exact := append(line, small[idx+1:]...)
	invoke(t, exact, true)
	invoke(t, append([]byte(" "), exact...), false)
	// Maximum escaped output remains within the pre-allocation output budget.
	h, r, v = base()
	h.Text = ""
	r[0].Text = strings.Repeat("\x00", 2048)
	v[0].Vector = v[1].Vector
	for i := 1; i < 8; i++ {
		x := r[0]
		x.ID = fmt.Sprint(i)
		r = append(r, x)
		v = append(v, vector{"vector", x.ID, v[0].Vector})
	}
	if out := invoke(t, encode(h, r, v), true); len(out) > maxOutputBytes {
		t.Fatal(len(out))
	}
}

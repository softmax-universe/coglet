// coglet-retention inspects already-authorized offline exports, never a store.
package main

import (
	"bufio"
	"bytes"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"math"
	"os"
	"strconv"
	"unicode/utf8"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

const (
	maxInput  = 1 << 20
	maxLine   = 4096
	maxOutput = 4 << 20
	maxRows   = surface.MaxRetentionRecords
)

var invalid = errors.New("invalid recording")

type report struct {
	Profile  string   `json:"profile"`
	Chances  []chance `json:"chances"`
	Retained []string `json:"proposed_retained_ids"`
	Dropped  []string `json:"proposed_dropped_ids"`
}
type chance struct {
	ID        string   `json:"id"`
	Retention *float64 `json:"retention,omitempty"`
	PPM       *uint64  `json:"chance_ppm,omitempty"`
}

func main() { os.Exit(run(os.Args[1:], os.Stdout, os.Stderr)) }
func run(args []string, stdout, stderr io.Writer) int {
	fail := func() int { fmt.Fprintln(stderr, "coglet-retention: invalid input or output"); return 1 }
	fs := flag.NewFlagSet("coglet-retention", flag.ContinueOnError)
	fs.SetOutput(io.Discard)
	path := fs.String("input", "", "existing synthetic or authorized JSONL export")
	if fs.Parse(args) != nil || fs.NArg() != 0 || *path == "" {
		return fail()
	}
	// Check before opening (avoid special files), then check the opened handle.
	info, err := os.Stat(*path)
	if err != nil || !info.Mode().IsRegular() || info.Size() > maxInput {
		return fail()
	}
	f, err := os.Open(*path)
	if err != nil {
		return fail()
	}
	defer f.Close()
	info, err = f.Stat()
	if err != nil || !info.Mode().IsRegular() || info.Size() > maxInput {
		return fail()
	}
	out, err := inspect(f)
	if err != nil {
		return fail()
	}
	// Worst case is bounded before Marshal: <=2048 rows, IDs <=128 bytes
	// (JSON escaping <=6x), and one chance plus one partition entry per ID.
	// 2048*(2*128*6+128)+256 < 4 MiB; capped writer avoids a large allocation.
	if len(out.Chances)*(2*surface.MaxRecallIDBytes*6+128)+256 > maxOutput {
		return fail()
	}
	var b bytes.Buffer
	w := &boundedWriter{&b, maxOutput}
	if err = json.NewEncoder(w).Encode(out); err != nil {
		return fail()
	}
	if n, err := stdout.Write(b.Bytes()); err != nil || n != b.Len() {
		return fail()
	}
	return 0
}

type boundedWriter struct {
	b    *bytes.Buffer
	left int
}

func (w *boundedWriter) Write(p []byte) (int, error) {
	if len(p) > w.left {
		return 0, invalid
	}
	w.left -= len(p)
	return w.b.Write(p)
}

// Flat exact-key objects only: no recursive allocation, null, duplicate keys,
// case-insensitive aliases or silently repaired UTF-16 escapes.
func object(line []byte, keys ...string) (map[string]any, error) {
	if !utf8.Valid(line) {
		return nil, invalid
	}
	d := json.NewDecoder(bytes.NewReader(line))
	d.UseNumber()
	t, e := d.Token()
	if e != nil || t != json.Delim('{') {
		return nil, invalid
	}
	allowed := map[string]bool{}
	for _, k := range keys {
		allowed[k] = true
	}
	m := map[string]any{}
	for d.More() {
		k, e := d.Token()
		if e != nil {
			return nil, invalid
		}
		s, ok := k.(string)
		if !ok || !allowed[s] {
			return nil, invalid
		}
		if _, ok = m[s]; ok {
			return nil, invalid
		}
		v, e := d.Token()
		if e != nil || v == nil {
			return nil, invalid
		}
		switch v.(type) {
		case string, bool, json.Number:
		default:
			return nil, invalid
		}
		m[s] = v
	}
	t, e = d.Token()
	if e != nil || t != json.Delim('}') || len(m) != len(keys) {
		return nil, invalid
	}
	if _, e = d.Token(); e != io.EOF {
		return nil, invalid
	}
	// Roundtrip strings alone doesn't detect escaped unpaired surrogates; scan
	// escape units in the bounded source before accepting decoder replacement.
	if !validEscapes(line) {
		return nil, invalid
	}
	return m, nil
}
func validEscapes(b []byte) bool {
	for i := 0; i < len(b); i++ {
		if b[i] != '\\' {
			continue
		}
		i++
		if i >= len(b) {
			return false
		}
		if b[i] != 'u' {
			continue
		}
		if i+4 >= len(b) {
			return false
		}
		n, e := strconv.ParseUint(string(b[i+1:i+5]), 16, 16)
		if e != nil {
			return false
		}
		i += 4
		if n >= 0xdc00 && n <= 0xdfff {
			return false
		}
		if n >= 0xd800 && n <= 0xdbff {
			if i+6 >= len(b) || b[i+1] != '\\' || b[i+2] != 'u' {
				return false
			}
			n, e = strconv.ParseUint(string(b[i+3:i+7]), 16, 16)
			if e != nil || n < 0xdc00 || n > 0xdfff {
				return false
			}
			i += 6
		}
	}
	return true
}
func number(m map[string]any, k string) (float64, error) {
	n, ok := m[k].(json.Number)
	if !ok {
		return 0, invalid
	}
	v, e := strconv.ParseFloat(string(n), 64)
	if e != nil || math.IsNaN(v) || math.IsInf(v, 0) || v < 0 {
		return 0, invalid
	}
	return v, nil
}
func integer(m map[string]any, k string) (uint64, error) {
	n, ok := m[k].(json.Number)
	if !ok {
		return 0, invalid
	}
	return strconv.ParseUint(string(n), 10, 64)
}
func text(m map[string]any, k string) (string, error) {
	v, ok := m[k].(string)
	if !ok {
		return "", invalid
	}
	return v, nil
}
func boolean(m map[string]any, k string) (bool, error) {
	v, ok := m[k].(bool)
	if !ok {
		return false, invalid
	}
	return v, nil
}

func inspect(r io.Reader) (*report, error) {
	// ReadSlice bounds each line before copying/decoding. LimitReader bounds
	// cumulative bytes even if the regular input grows after its stat.
	lr := &io.LimitedReader{R: r, N: maxInput + 1}
	br := bufio.NewReaderSize(lr, maxLine+2)
	read := func() ([]byte, error) {
		b, e := br.ReadSlice('\n')
		if e == bufio.ErrBufferFull || len(b) > maxLine+1 || lr.N == 0 {
			return nil, invalid
		}
		if e != nil && e != io.EOF {
			return nil, e
		}
		if len(b) > 0 && b[len(b)-1] == '\n' {
			b = b[:len(b)-1]
		}
		if len(b) > maxLine {
			return nil, invalid
		}
		return b, e
	}
	line, err := read()
	if err != nil && err != io.EOF {
		return nil, err
	}
	// Uniform header, all fields required. at/now are caller logical days;
	// exact mode requires both zero and uses explicit elapsed_ms in each row.
	h, err := object(line, "mode", "at", "now", "limit")
	if err != nil {
		return nil, err
	}
	mode, err := text(h, "mode")
	if err != nil {
		return nil, err
	}
	at, err := number(h, "at")
	if err != nil {
		return nil, err
	}
	now, err := number(h, "now")
	if err != nil || now < at {
		return nil, invalid
	}
	limit, err := integer(h, "limit")
	if err != nil || limit > maxRows {
		return nil, invalid
	}
	if mode != "initialize" && mode != "sweep" && mode != "chance" {
		return nil, invalid
	}
	if mode == "chance" && (at != 0 || now != 0 || limit != 0) {
		return nil, invalid
	}
	seeds := []surface.RetentionSeed{}
	records := []surface.RetentionRecord{}
	out := &report{Profile: mode, Chances: []chance{}, Retained: []string{}, Dropped: []string{}}
	seen := map[string]bool{}
	rows := 0
	for {
		line, e := read()
		if e == io.EOF && len(line) == 0 {
			break
		}
		if e != nil && e != io.EOF {
			return nil, e
		}
		if rows == maxRows {
			return nil, invalid
		}
		rows++
		keys := []string{"id", "last_used", "stability", "pinned"}
		if mode == "initialize" {
			keys = []string{"id", "kind", "weight", "pinned"}
		}
		if mode == "chance" {
			keys = []string{"id", "elapsed_ms", "stability_ms", "pinned"}
		}
		m, e := object(line, keys...)
		if e != nil {
			return nil, e
		}
		id, e := text(m, "id")
		if e != nil || seen[id] {
			return nil, invalid
		}
		seen[id] = true
		pinned, e := boolean(m, "pinned")
		if e != nil {
			return nil, e
		}
		// Use shipped validation of IDs, without implementing a second grammar.
		if _, e = surface.InitializeRetention([]surface.RetentionSeed{{ID: id, Kind: surface.RetentionEpisode, Weight: 1}}, 0); e != nil {
			return nil, e
		}
		switch mode {
		case "initialize":
			kind, e := text(m, "kind")
			if e != nil {
				return nil, e
			}
			weight, e := number(m, "weight")
			if e != nil {
				return nil, e
			}
			seeds = append(seeds, surface.RetentionSeed{ID: id, Kind: surface.RetentionKind(kind), Weight: weight, Pinned: pinned})
		case "sweep":
			last, e := number(m, "last_used")
			if e != nil {
				return nil, e
			}
			stability, e := number(m, "stability")
			if e != nil {
				return nil, e
			}
			records = append(records, surface.RetentionRecord{ID: id, LastUsed: last, Stability: stability, Pinned: pinned})
		case "chance":
			elapsed, e := integer(m, "elapsed_ms")
			if e != nil {
				return nil, e
			}
			stability, e := integer(m, "stability_ms")
			if e != nil {
				return nil, e
			}
			ppm := surface.RecallChancePPM(elapsed, stability)
			if pinned {
				ppm = surface.RecallPPM
			}
			out.Chances = append(out.Chances, chance{ID: id, PPM: &ppm})
		}
		if e == io.EOF {
			break
		}
	}
	if mode == "chance" {
		return out, nil
	}
	if mode == "initialize" {
		records, err = surface.InitializeRetention(seeds, at)
		if err != nil {
			return nil, err
		}
	}
	out.Dropped, err = surface.SweepRetention(records, now, int(limit))
	if err != nil {
		return nil, err
	}
	dropped := map[string]bool{}
	for _, id := range out.Dropped {
		dropped[id] = true
	}
	for _, r := range records {
		v, e := surface.RetentionDecay(now-r.LastUsed, r.Stability)
		if e != nil {
			return nil, e
		}
		if r.Pinned {
			v = 1
		}
		out.Chances = append(out.Chances, chance{ID: r.ID, Retention: &v})
		if !dropped[r.ID] {
			out.Retained = append(out.Retained, r.ID)
		}
	}
	return out, nil
}

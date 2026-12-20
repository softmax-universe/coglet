// coglet-unbidden inspects explicit offline recall decisions, never a memory store.
package main

import (
	"bufio"
	"bytes"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"os"
	"strconv"
	"unicode/utf8"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

const (
	maxInput     = 8 << 20
	maxLine      = 32 << 10
	maxOutput    = 4 << 20
	maxDecisions = 128
	maxPending   = 64
)

var invalid = errors.New("invalid recording")

type result struct {
	Op    string                      `json:"op"`
	Name  string                      `json:"name"`
	Hit   *surface.RecallHit          `json:"hit"`
	State surface.UnbiddenRecallState `json:"state"`
}

func main() { os.Exit(run(os.Args[1:], os.Stdout, os.Stderr)) }
func run(args []string, stdout, stderr io.Writer) int {
	fail := func() int { fmt.Fprintln(stderr, "coglet-unbidden: invalid input or output"); return 1 }
	fs := flag.NewFlagSet("coglet-unbidden", flag.ContinueOnError)
	fs.SetOutput(io.Discard)
	path := fs.String("input", "", "authorized or synthetic JSONL recording")
	if fs.Parse(args) != nil || fs.NArg() != 0 || *path == "" {
		return fail()
	}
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
	if n, err := stdout.Write(out); err != nil || n != len(out) {
		return fail()
	}
	return 0
}

// Only bounded flat objects and a bounded tags array are decoded. Exact keys,
// duplicate keys, null, nested values, invalid UTF-8/UTF-16 and trailing JSON
// are refused rather than silently repaired by encoding/json.
func object(line []byte) (map[string]any, error) {
	if !utf8.Valid(line) || !validEscapes(line) {
		return nil, invalid
	}
	d := json.NewDecoder(bytes.NewReader(line))
	d.UseNumber()
	t, err := d.Token()
	if err != nil || t != json.Delim('{') {
		return nil, invalid
	}
	m := make(map[string]any)
	for d.More() {
		if len(m) == 10 {
			return nil, invalid
		}
		k, err := d.Token()
		if err != nil {
			return nil, invalid
		}
		key, ok := k.(string)
		if !ok {
			return nil, invalid
		}
		if _, exists := m[key]; exists {
			return nil, invalid
		}
		v, err := d.Token()
		if err != nil || v == nil {
			return nil, invalid
		}
		if v == json.Delim('[') {
			if key != "tags" {
				return nil, invalid
			}
			tags := []string{}
			for d.More() {
				if len(tags) == surface.MaxRecallTags {
					return nil, invalid
				}
				v, err := d.Token()
				if err != nil {
					return nil, invalid
				}
				s, ok := v.(string)
				if !ok || len(s) > surface.MaxRecallTagBytes {
					return nil, invalid
				}
				tags = append(tags, s)
			}
			if t, err := d.Token(); err != nil || t != json.Delim(']') {
				return nil, invalid
			}
			m[key] = tags
		} else {
			switch v.(type) {
			case string, bool, json.Number:
				m[key] = v
			default:
				return nil, invalid
			}
		}
	}
	if t, err := d.Token(); err != nil || t != json.Delim('}') {
		return nil, invalid
	}
	if _, err := d.Token(); err != io.EOF {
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
		n, err := strconv.ParseUint(string(b[i+1:i+5]), 16, 16)
		if err != nil {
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
			n, err = strconv.ParseUint(string(b[i+3:i+7]), 16, 16)
			if err != nil || n < 0xdc00 || n > 0xdfff {
				return false
			}
			i += 6
		}
	}
	return true
}
func keys(m map[string]any, names ...string) bool {
	if len(m) != len(names)+1 {
		return false
	}
	for _, k := range names {
		if _, ok := m[k]; !ok {
			return false
		}
	}
	return true
}
func text(m map[string]any, k string) (string, error) {
	v, ok := m[k].(string)
	if !ok {
		return "", invalid
	}
	return v, nil
}
func integer(m map[string]any, k string) (uint64, error) {
	v, ok := m[k].(json.Number)
	if !ok {
		return 0, invalid
	}
	return strconv.ParseUint(string(v), 10, 64)
}

// Accumulate conversion errors without letting a malformed number become zero.
type fields struct {
	m   map[string]any
	err error
}

func (f *fields) s(k string) string {
	v, e := text(f.m, k)
	if e != nil {
		f.err = e
	}
	return v
}
func (f *fields) u(k string) uint64 {
	v, e := integer(f.m, k)
	if e != nil {
		f.err = e
	}
	return v
}
func (f *fields) u32(k string) uint32 {
	v := f.u(k)
	if v > 1<<32-1 {
		f.err = invalid
	}
	return uint32(v)
}
func (f *fields) tags() []string {
	v, ok := f.m["tags"].([]string)
	if !ok {
		f.err = invalid
	}
	return v
}
func (f *fields) b(k string) bool {
	v, ok := f.m[k].(bool)
	if !ok {
		f.err = invalid
	}
	return v
}

type cappedBuffer struct{ bytes.Buffer }

func (b *cappedBuffer) Write(p []byte) (int, error) {
	if len(p) > maxOutput-b.Len() {
		return 0, invalid
	}
	return b.Buffer.Write(p)
}
func inspect(r io.Reader) ([]byte, error) {
	// LimitReader also fences a file that grows after Stat. Scanner has a fixed
	// buffer: no unbounded line allocation. Row/count checks precede append.
	limited := &io.LimitedReader{R: r, N: maxInput + 1}
	scan := bufio.NewScanner(limited)
	scan.Buffer(make([]byte, maxLine+1), maxLine+1)
	var state surface.UnbiddenRecallState
	records := []surface.RecallRecord{}
	pending := map[string]*surface.UnbiddenRecallPreview{}
	used := map[string]bool{}
	var out cappedBuffer
	enc := json.NewEncoder(&out)
	rows, decisions := 0, 0
	started := false
	validate := func() error {
		now := state.LastCommittedMS
		for _, rec := range records {
			if rec.LastUsedMS > now {
				now = rec.LastUsedMS
			}
		}
		_, err := surface.UnbiddenRecall(records, surface.RecallQuery{}, now, 0, state)
		return err
	}
	for scan.Scan() {
		if len(scan.Bytes()) > maxLine || rows >= 1+2*surface.MaxRecallRecords+maxDecisions {
			return nil, invalid
		}
		m, err := object(scan.Bytes())
		if err != nil {
			return nil, err
		}
		f := fields{m: m}
		op := f.s("op")
		if rows == 0 && op != "snapshot" {
			return nil, invalid
		}
		rows++
		switch op {
		case "snapshot":
			if rows != 1 || !keys(m, "revision", "last_committed_ms") {
				return nil, invalid
			}
			state.Revision = f.u("revision")
			state.LastCommittedMS = f.u("last_committed_ms")
		case "cooldown":
			if started || !keys(m, "id", "until_ms") || len(state.Entries) == surface.MaxRecallRecords {
				return nil, invalid
			}
			state.Entries = append(state.Entries, surface.UnbiddenCooldown{ID: f.s("id"), UntilMS: f.u("until_ms")})
		case "record":
			if started || !keys(m, "id", "text", "tags", "weight_permille", "pinned", "last_used_ms", "stability_ms") || len(records) == surface.MaxRecallRecords {
				return nil, invalid
			}
			records = append(records, surface.RecallRecord{ID: f.s("id"), Text: f.s("text"), Tags: f.tags(), WeightPermille: f.u32("weight_permille"), Pinned: f.b("pinned"), LastUsedMS: f.u("last_used_ms"), StabilityMS: f.u("stability_ms")})
		case "preview", "accept", "reject":
			if !started {
				if err := validate(); err != nil {
					return nil, err
				}
				started = true
			}
			if decisions == maxDecisions {
				return nil, invalid
			}
			decisions++
			name := f.s("name")
			if len(name) == 0 || len(name) > surface.MaxRecallIDBytes {
				return nil, invalid
			}
			var hit *surface.RecallHit
			if op == "preview" {
				if !keys(m, "name", "text", "tags", "seed", "limit", "forgetfulness_permille", "now_ms", "cooldown_ms") || used[name] || len(pending) == maxPending {
					return nil, invalid
				}
				limit := f.u("limit")
				if limit > 1 {
					return nil, invalid
				}
				q := surface.RecallQuery{Text: f.s("text"), Tags: f.tags(), Seed: f.u("seed"), Limit: int(limit), ForgetfulnessPermille: f.u32("forgetfulness_permille")}
				now, cooldown := f.u("now_ms"), f.u("cooldown_ms")
				if f.err != nil {
					return nil, f.err
				}
				p, err := surface.UnbiddenRecall(records, q, now, cooldown, state)
				if err != nil {
					return nil, err
				}
				used[name] = true
				if p != nil {
					pending[name] = p
					h := p.Record()
					hit = &h
				}
			} else {
				if !keys(m, "name") {
					return nil, invalid
				}
				p, ok := pending[name]
				if !ok {
					return nil, invalid
				}
				if op == "accept" {
					if err := p.Commit(&state); err != nil {
						return nil, err
					}
				}
				delete(pending, name)
			}
			if err := enc.Encode(result{Op: op, Name: name, Hit: hit, State: state}); err != nil {
				return nil, err
			}
		default:
			return nil, invalid
		}
		if f.err != nil {
			return nil, f.err
		}
	}
	if scan.Err() != nil || limited.N == 0 || rows == 0 {
		return nil, invalid
	}
	if err := validate(); err != nil {
		return nil, err
	}
	// Snapshot is always emitted, including disabled/no-match recordings.
	if err := enc.Encode(result{Op: "final", State: state}); err != nil {
		return nil, err
	}
	return out.Bytes(), nil
}

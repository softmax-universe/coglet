// coglet-reinforce replays explicit, already-authorized recall transactions offline.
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
	"reflect"
	"strconv"
	"unicode/utf8"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

const (
	maxLine       = 8 << 20
	maxInput      = 16 << 20
	maxOperations = 1024
	// Every output row has at most 128 ID bytes, 2048 text bytes, 8*128 tag
	// bytes (each escaped to at most six bytes), plus <1024 metadata bytes.
	maxOutput = surface.MaxRecallRecords*(6*(128+2048+8*128)+1024) + 128
)

var invalid = errors.New("invalid recording")

type transaction struct {
	Op                    string                              `json:"op"`
	NowMS                 uint64                              `json:"now_ms"`
	Records               []surface.RecallInitialRecord       `json:"records"`
	Snapshot              surface.RecallReinforcementSnapshot `json:"snapshot"`
	IDs                   []string                            `json:"ids"`
	ForgetfulnessPermille uint32                              `json:"forgetfulness_permille"`
}

func main() { os.Exit(run(os.Args[1:], os.Stdout, os.Stderr)) }
func run(args []string, stdout, stderr io.Writer) int {
	fail := func() int { fmt.Fprintln(stderr, "coglet-reinforce: invalid input or output"); return 1 }
	fs := flag.NewFlagSet("coglet-reinforce", flag.ContinueOnError)
	fs.SetOutput(io.Discard)
	path := fs.String("input", "", "authorized JSONL recording")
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
	snapshot, err := replay(f)
	if err != nil {
		return fail()
	}
	// SDK validation bounds every row before the encoder allocates its buffer.
	var b bytes.Buffer
	if err = json.NewEncoder(&cappedWriter{b: &b, left: maxOutput}).Encode(snapshot); err != nil {
		return fail()
	}
	if n, err := stdout.Write(b.Bytes()); err != nil || n != b.Len() {
		return fail()
	}
	return 0
}

type cappedWriter struct {
	b    *bytes.Buffer
	left int
}

func (w *cappedWriter) Write(p []byte) (int, error) {
	if len(p) > w.left {
		return 0, invalid
	}
	w.left -= len(p)
	return w.b.Write(p)
}

func replay(r io.Reader) (*surface.RecallReinforcementSnapshot, error) {
	lr := &io.LimitedReader{R: r, N: maxInput + 1}
	br := bufio.NewReaderSize(lr, maxLine+2)
	var state *surface.RecallReinforcementSnapshot
	for count := 0; ; count++ {
		line, err := br.ReadSlice('\n')
		if lr.N == 0 || err == bufio.ErrBufferFull {
			return nil, invalid
		}
		if err != nil && err != io.EOF {
			return nil, err
		}
		if err == io.EOF && len(line) == 0 {
			break
		}
		if count == maxOperations {
			return nil, invalid
		}
		line = bytes.TrimSuffix(line, []byte{'\n'})
		if len(line) > maxLine {
			return nil, invalid
		}
		tx, err := parse(line)
		if err != nil {
			return nil, err
		}
		switch tx.Op {
		case "initialize":
			if state != nil {
				return nil, invalid
			}
			state, err = surface.InitializeRecallReinforcement(tx.Records, tx.NowMS)
		case "snapshot":
			if state != nil {
				return nil, invalid
			}
			// An empty touch validates ALL snapshot rows and preserves its clock.
			state, err = surface.TouchRecall(tx.Snapshot, nil, tx.Snapshot.ClockMS, 0)
		case "touch":
			if state == nil {
				return nil, invalid
			}
			state, err = surface.TouchRecall(*state, tx.IDs, tx.NowMS, tx.ForgetfulnessPermille)
		default:
			return nil, invalid
		}
		if err != nil {
			return nil, err
		}
	}
	if state == nil {
		return nil, invalid
	}
	return state, nil
}

// Preflight the bounded source before typed decoding allocates record/tag/ID
// slices. Reflection describes the shipped SDK's JSON fields, not its scoring
// or validation rules. Require exact keys (including case), all fields, no
// duplicates, bounded counts, correct scalar types, and no trailing JSON.
func parse(line []byte) (*transaction, error) {
	if !utf8.Valid(line) || !validEscapes(line) {
		return nil, invalid
	}
	d := json.NewDecoder(bytes.NewReader(line))
	d.UseNumber()
	fields, op, err := checkObject(d, reflect.TypeOf(transaction{}), true)
	if err != nil {
		return nil, err
	}
	required := map[string][]string{
		"initialize": {"op", "now_ms", "records"},
		"snapshot":   {"op", "snapshot"},
		"touch":      {"op", "now_ms", "ids", "forgetfulness_permille"},
	}[op]
	if required == nil || len(fields) != len(required) {
		return nil, invalid
	}
	for _, k := range required {
		if !fields[k] {
			return nil, invalid
		}
	}
	if _, err = d.Token(); err != io.EOF {
		return nil, invalid
	}
	var tx transaction
	if err = json.Unmarshal(line, &tx); err != nil {
		return nil, invalid
	}
	return &tx, nil
}
func checkObject(d *json.Decoder, typ reflect.Type, root bool) (map[string]bool, string, error) {
	t, err := d.Token()
	if err != nil || t != json.Delim('{') {
		return nil, "", invalid
	}
	schema := map[string]reflect.Type{}
	for i := 0; i < typ.NumField(); i++ {
		f := typ.Field(i)
		key := f.Tag.Get("json")
		if key == "" {
			key = f.Name
		}
		schema[key] = f.Type
	}
	seen := map[string]bool{}
	op := ""
	for d.More() {
		t, err = d.Token()
		if err != nil {
			return nil, "", invalid
		}
		key, ok := t.(string)
		ft, known := schema[key]
		if !ok || !known || seen[key] {
			return nil, "", invalid
		}
		seen[key] = true
		if root && key == "op" {
			t, err = d.Token()
			if err != nil {
				return nil, "", invalid
			}
			op, ok = t.(string)
			if !ok || len(op) > 16 {
				return nil, "", invalid
			}
		} else if err = checkValue(d, ft, key); err != nil {
			return nil, "", err
		}
	}
	t, err = d.Token()
	if err != nil || t != json.Delim('}') || (!root && len(seen) != len(schema)) {
		return nil, "", invalid
	}
	return seen, op, nil
}
func checkValue(d *json.Decoder, typ reflect.Type, key string) error {
	if typ.Kind() == reflect.Struct {
		_, _, err := checkObject(d, typ, false)
		return err
	}
	t, err := d.Token()
	if err != nil {
		return invalid
	}
	switch typ.Kind() {
	case reflect.Slice:
		// SDK snapshots encode absent tags as null; all other arrays are required.
		if t == nil && key == "Tags" {
			return nil
		}
		if t != json.Delim('[') {
			return invalid
		}
		limit := surface.MaxRecallRecords
		if key == "Tags" {
			limit = surface.MaxRecallTags
		}
		for n := 0; d.More(); n++ {
			if n == limit {
				return invalid
			}
			itemKey := key
			if key == "ids" {
				itemKey = "ID"
			}
			if key == "Tags" {
				itemKey = "Tag"
			}
			if err = checkValue(d, typ.Elem(), itemKey); err != nil {
				return err
			}
		}
		t, err = d.Token()
		if err != nil || t != json.Delim(']') {
			return invalid
		}
	case reflect.String:
		s, ok := t.(string)
		if !ok {
			return invalid
		}
		limit := surface.MaxRecallIDBytes
		if key == "Text" {
			limit = surface.MaxRecallTextBytes
		}
		if key == "Kind" {
			limit = 16
		}
		if len(s) > limit {
			return invalid
		}
	case reflect.Bool:
		if _, ok := t.(bool); !ok {
			return invalid
		}
	case reflect.Uint64, reflect.Uint32:
		n, ok := t.(json.Number)
		if !ok {
			return invalid
		}
		if _, err = strconv.ParseUint(string(n), 10, typ.Bits()); err != nil {
			return invalid
		}
	default:
		return invalid
	}
	return nil
}

// encoding/json otherwise silently replaces invalid UTF-16 with U+FFFD.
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

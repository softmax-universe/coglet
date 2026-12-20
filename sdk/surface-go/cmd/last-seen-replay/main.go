// last-seen-replay consumes explicit offline observations, not live state.
package main

import (
	"bytes"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"sort"
	"strconv"
	"syscall"
	"unicode/utf8"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

const (
	maxInput   = 4 * 1024 * 1024
	maxLine    = 16 * 1024
	maxRecords = 8192
	maxOutput  = 8 * 1024 * 1024
)

type observation struct {
	reader, thing string
	state         *string
	logical       uint64
}
type key struct{ reader, thing string }
type row struct {
	Reader string `json:"reader"`
	Thing  string `json:"thing"`
	State  string `json:"state"`
}
type change struct {
	Record  int     `json:"record"`
	Reader  string  `json:"reader"`
	Logical uint64  `json:"logical"`
	Thing   string  `json:"thing"`
	Was     string  `json:"was"`
	Now     *string `json:"now"`
	Report  string  `json:"report"`
}
type report struct {
	Diffs   []change `json:"diffs"`
	Rows    []row    `json:"rows"`
	Logical uint64   `json:"logical"`
}

// encoding/json repairs lone UTF-16 surrogates. Reject them instead, while
// accepting paired escapes and literal Unicode. Escaped backslashes are skipped.
func stringValue(raw json.RawMessage) (string, error) {
	var s string
	if len(raw) == 0 || raw[0] != '"' {
		return "", fmt.Errorf("expected string")
	}
	if err := json.Unmarshal(raw, &s); err != nil {
		return "", err
	}
	for i := 1; i < len(raw)-1; i++ {
		if raw[i] != '\\' {
			continue
		}
		i++
		if raw[i] != 'u' {
			continue
		}
		v, _ := strconv.ParseUint(string(raw[i+1:i+5]), 16, 16)
		i += 4
		if v >= 0xdc00 && v <= 0xdfff {
			return "", fmt.Errorf("unpaired surrogate")
		}
		if v >= 0xd800 && v <= 0xdbff {
			if i+6 >= len(raw) || raw[i+1] != '\\' || raw[i+2] != 'u' {
				return "", fmt.Errorf("unpaired surrogate")
			}
			w, err := strconv.ParseUint(string(raw[i+3:i+7]), 16, 16)
			if err != nil || w < 0xdc00 || w > 0xdfff {
				return "", fmt.Errorf("unpaired surrogate")
			}
			i += 6
		}
	}
	return s, nil
}

func parse(line []byte) (observation, error) {
	var o observation
	if !utf8.Valid(line) {
		return o, fmt.Errorf("invalid UTF-8")
	}
	d := json.NewDecoder(bytes.NewReader(line))
	tok, err := d.Token()
	if err != nil || tok != json.Delim('{') {
		return o, fmt.Errorf("expected object")
	}
	fields := map[string]json.RawMessage{}
	for d.More() {
		t, err := d.Token()
		if err != nil {
			return o, err
		}
		name, ok := t.(string)
		if !ok {
			return o, fmt.Errorf("invalid field")
		}
		// Compare decoded keys so alternate JSON spellings cannot hide duplicates.
		if name != "reader" && name != "thing" && name != "state" && name != "logical" {
			return o, fmt.Errorf("unknown field")
		}
		if _, exists := fields[name]; exists {
			return o, fmt.Errorf("duplicate field")
		}
		var value json.RawMessage
		if err := d.Decode(&value); err != nil {
			return o, err
		}
		fields[name] = value
	}
	if _, err := d.Token(); err != nil {
		return o, err
	}
	if err := d.Decode(new(any)); err != io.EOF {
		return o, fmt.Errorf("trailing data")
	}
	if len(fields) != 4 {
		return o, fmt.Errorf("all four fields are required")
	}
	if o.reader, err = stringValue(fields["reader"]); err != nil {
		return o, err
	}
	if o.thing, err = stringValue(fields["thing"]); err != nil {
		return o, err
	}
	if !bytes.Equal(fields["state"], []byte("null")) {
		s, err := stringValue(fields["state"])
		if err != nil {
			return o, err
		}
		o.state = &s
	}
	raw := fields["logical"]
	if len(raw) == 0 {
		return o, fmt.Errorf("expected unsigned integer")
	}
	for _, b := range raw {
		if b < '0' || b > '9' {
			return o, fmt.Errorf("expected unsigned integer")
		}
	}
	o.logical, err = strconv.ParseUint(string(raw), 10, 64)
	return o, err
}

func replay(input io.Reader) ([]byte, error) {
	// LimitReader observes one extra byte so growth after Stat cannot bypass the
	// file bound. ReadAll also prevents late read errors producing a report.
	data, err := io.ReadAll(io.LimitReader(input, maxInput+1))
	if err != nil {
		return nil, err
	}
	if len(data) > maxInput {
		return nil, fmt.Errorf("input exceeds %d bytes", maxInput)
	}
	if len(data) == 0 || data[len(data)-1] != '\n' {
		return nil, fmt.Errorf("nonempty newline-terminated JSONL required")
	}
	table := surface.LastSeenTable{}
	// This projection exists only to serialize final rows; Look alone decides
	// validation, clock, capacity and which observations emit a diff.
	rows := map[key]string{}
	result := report{Diffs: []change{}, Rows: []row{}}
	lines := bytes.Split(data[:len(data)-1], []byte{'\n'})
	if len(lines) > maxRecords {
		return nil, fmt.Errorf("record limit exceeded")
	}
	for index, line := range lines {
		n := index + 1
		if len(line) > maxLine {
			return nil, fmt.Errorf("line %d exceeds byte limit", n)
		}
		o, err := parse(line)
		if err != nil {
			return nil, fmt.Errorf("record %d: %w", n, err)
		}
		diff, err := table.Look(o.reader, o.thing, o.state, o.logical)
		if err != nil {
			return nil, fmt.Errorf("record %d: %w", n, err)
		}
		k := key{o.reader, o.thing}
		if o.state == nil {
			delete(rows, k)
		} else {
			rows[k] = *o.state
		}
		if diff != nil {
			result.Diffs = append(result.Diffs, change{n, o.reader, o.logical, diff.Thing, diff.Was, diff.Now, diff.Render()})
		}
	}
	if len(rows) != table.Len() {
		return nil, fmt.Errorf("final row count mismatch")
	}
	for k, state := range rows {
		result.Rows = append(result.Rows, row{k.reader, k.thing, state})
	}
	sort.Slice(result.Rows, func(i, j int) bool {
		a, b := result.Rows[i], result.Rows[j]
		if a.Reader != b.Reader {
			return a.Reader < b.Reader
		}
		return a.Thing < b.Thing
	})
	result.Logical = table.LogicalTime()
	output, err := json.Marshal(result)
	if err != nil {
		return nil, err
	}
	output = append(output, '\n')
	if len(output) > maxOutput {
		return nil, fmt.Errorf("output exceeds %d bytes", maxOutput)
	}
	return output, nil
}

func run(args []string, stdout io.Writer) error {
	if len(args) != 1 {
		return fmt.Errorf("usage: last-seen-replay RECORDING.jsonl")
	}
	// O_NONBLOCK prevents a FIFO from hanging before descriptor validation.
	// It has no effect on regular-file reads on the supported Unix platforms.
	f, err := os.OpenFile(args[0], os.O_RDONLY|syscall.O_NONBLOCK, 0)
	if err != nil {
		return fmt.Errorf("open recording: %w", err)
	}
	defer f.Close()
	info, err := f.Stat()
	if err != nil {
		return err
	}
	if !info.Mode().IsRegular() || info.Size() > maxInput {
		return fmt.Errorf("recording must be a regular file of at most %d bytes", maxInput)
	}
	output, err := replay(f)
	if err != nil {
		return err
	}
	n, err := stdout.Write(output)
	if err == nil && n != len(output) {
		return io.ErrShortWrite
	}
	return err
}
func main() {
	if err := run(os.Args[1:], os.Stdout); err != nil {
		fmt.Fprintln(os.Stderr, "last-seen-replay:", err)
		os.Exit(1)
	}
}

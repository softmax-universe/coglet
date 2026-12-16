// coglet-recall ranks caller-exported recordings without opening a store.
package main

import (
	"bufio"
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"strconv"
	"unicode/utf8"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

const (
	maxInputBytes      = 16 << 20
	maxLineBytes       = 16 << 10 // includes the required LF
	maxRows            = 1 + surface.MaxRecallRecords + surface.MaxRecallVectors
	maxOutputBytes     = 128 << 10
	maxProvenanceBytes = 256
)

type header struct {
	Kind          string   `json:"kind"`
	Provenance    string   `json:"provenance"`
	NowMS         uint64   `json:"now_ms"`
	Text          string   `json:"text"`
	Tags          []string `json:"tags"`
	Seed          uint64   `json:"seed"`
	Limit         int      `json:"limit"`
	Forgetfulness uint32   `json:"forgetfulness_permille"`
	QueryKey      string   `json:"query_key"`
	Baseline      uint32   `json:"baseline_ppm"`
}
type record struct {
	Kind      string   `json:"kind"`
	ID        string   `json:"id"`
	Text      string   `json:"text"`
	Tags      []string `json:"tags"`
	Weight    uint32   `json:"weight_permille"`
	Pinned    bool     `json:"pinned"`
	LastUsed  uint64   `json:"last_used_ms"`
	Stability uint64   `json:"stability_ms"`
}
type vector struct {
	Kind   string  `json:"kind"`
	Key    string  `json:"key"`
	Vector []int16 `json:"vector"`
}
type hit struct {
	ID     string `json:"id"`
	Score  uint64 `json:"score"`
	Text   string `json:"text"`
	Chance uint64 `json:"chance_ppm"`
}
type result struct {
	Provenance string `json:"caller_supplied_provenance"`
	NowMS      uint64 `json:"caller_supplied_now_ms"`
	Hits       []hit  `json:"hits"`
}

func main() { os.Exit(run(os.Args[1:], os.Stdin, os.Stdout, os.Stderr)) }

func run(args []string, input io.Reader, output, diagnostic io.Writer) int {
	fail := func() int { fmt.Fprintln(diagnostic, "coglet-recall: invalid input or output"); return 1 }
	if len(args) != 0 {
		return fail()
	}
	// Fixed-size line storage and a total-byte reader fence precede decoding.
	r := bufio.NewReaderSize(io.LimitReader(input, maxInputBytes+1), maxLineBytes)
	var h header
	records := []surface.RecallRecord{}
	vectors := []surface.RecordedRecallVector{}
	total, rows := 0, 0
	for {
		line, err := r.ReadSlice('\n')
		if err == io.EOF && len(line) == 0 {
			break
		}
		total += len(line)
		if err != nil || total > maxInputBytes || len(line) > maxLineBytes || rows == maxRows {
			return fail()
		}
		kind, err := validateLine(line)
		if err != nil {
			return fail()
		}
		switch kind {
		case "query":
			if rows != 0 || json.Unmarshal(line, &h) != nil || len(h.Provenance) == 0 || len(h.Provenance) > maxProvenanceBytes {
				return fail()
			}
		case "record":
			if rows == 0 || len(records) == surface.MaxRecallRecords {
				return fail()
			}
			var x record
			if json.Unmarshal(line, &x) != nil {
				return fail()
			}
			records = append(records, surface.RecallRecord{ID: x.ID, Text: x.Text, Tags: x.Tags, WeightPermille: x.Weight, Pinned: x.Pinned, LastUsedMS: x.LastUsed, StabilityMS: x.Stability})
		case "vector":
			if rows == 0 || len(vectors) == surface.MaxRecallVectors {
				return fail()
			}
			var x vector
			if json.Unmarshal(line, &x) != nil {
				return fail()
			}
			vectors = append(vectors, surface.RecordedRecallVector{Key: x.Key, Vector: x.Vector})
		default:
			return fail()
		}
		rows++
	}
	if rows == 0 {
		return fail()
	}
	q := surface.EmbeddingRecallQuery{RecallQuery: surface.RecallQuery{Text: h.Text, Tags: h.Tags, Seed: h.Seed, Limit: h.Limit, ForgetfulnessPermille: h.Forgetfulness}, QueryKey: h.QueryKey, BaselinePPM: h.Baseline}
	hits, err := surface.SelectEmbeddingRecall(records, q, vectors, h.NowMS)
	if err != nil {
		return fail()
	}
	out := result{Provenance: h.Provenance, NowMS: h.NowMS, Hits: []hit{}}
	// Conservative JSON escaping bound (six bytes per UTF-8 byte), before
	// constructing output or marshaling. All numerical fields fit 20 digits.
	bound := 256 + 6*len(h.Provenance)
	for _, x := range hits {
		bound += 128 + 6*(len(x.ID)+len(x.Text))
	}
	if bound+1 > maxOutputBytes {
		return fail()
	}
	for _, x := range hits {
		out.Hits = append(out.Hits, hit{x.ID, x.Score, x.Text, x.ChancePPM})
	}
	b, err := json.Marshal(out)
	if err != nil || len(b)+1 > maxOutputBytes {
		return fail()
	}
	b = append(b, '\n')
	if n, err := output.Write(b); err != nil || n != len(b) {
		return fail()
	}
	return 0
}

// Flat exact schemas require every field, reject null, duplicate decoded keys,
// unknown/case-folded fields, nesting, floats and oversized arrays. SDK owns
// all recall semantics and content/range validation after transport validation.
var schemas = map[string]map[string]string{
	"query":  {"kind": "s", "provenance": "s", "now_ms": "u", "text": "s", "tags": "tags", "seed": "u", "limit": "u", "forgetfulness_permille": "u", "query_key": "s", "baseline_ppm": "u"},
	"record": {"kind": "s", "id": "s", "text": "s", "tags": "tags", "weight_permille": "u", "pinned": "b", "last_used_ms": "u", "stability_ms": "u"},
	"vector": {"kind": "s", "key": "s", "vector": "vector"},
}

func validateLine(b []byte) (string, error) {
	bad := errors.New("shape")
	if !utf8.Valid(b) || !validSurrogates(b) {
		return "", bad
	}
	d := json.NewDecoder(bytes.NewReader(b))
	d.UseNumber()
	t, err := d.Token()
	if err != nil || t != json.Delim('{') {
		return "", bad
	}
	// Decode one bounded field at a time; kind need not be first.
	fields := map[string]string{}
	kind := ""
	for d.More() {
		t, err = d.Token()
		if err != nil {
			return "", bad
		}
		key, ok := t.(string)
		if !ok {
			return "", bad
		}
		if _, exists := fields[key]; exists || len(fields) >= 10 {
			return "", bad
		}
		t, err = d.Token()
		if err != nil {
			return "", bad
		}
		typ := ""
		switch v := t.(type) {
		case string:
			typ = "s"
			if key == "kind" {
				kind = v
			}
		case bool:
			typ = "b"
		case json.Number:
			if _, err := strconv.ParseUint(string(v), 10, 64); err != nil {
				return "", bad
			}
			typ = "u"
		case json.Delim:
			if v != '[' || (key != "tags" && key != "vector") {
				return "", bad
			}
			typ = key
			count, limit := 0, surface.MaxRecallTags
			if key == "vector" {
				limit = surface.MaxRecallVectorDimensions
			}
			for d.More() {
				if count == limit {
					return "", bad
				}
				count++
				a, err := d.Token()
				if err != nil {
					return "", bad
				}
				if key == "tags" {
					if _, ok := a.(string); !ok {
						return "", bad
					}
				} else {
					n, ok := a.(json.Number)
					if !ok {
						return "", bad
					}
					if _, err := strconv.ParseInt(string(n), 10, 16); err != nil {
						return "", bad
					}
				}
			}
			if t, err = d.Token(); err != nil || t != json.Delim(']') {
				return "", bad
			}
		default:
			return "", bad
		}
		fields[key] = typ
	}
	if t, err = d.Token(); err != nil || t != json.Delim('}') {
		return "", bad
	}
	if _, err = d.Token(); err != io.EOF {
		return "", bad
	}
	schema, ok := schemas[kind]
	if !ok || len(schema) != len(fields) {
		return "", bad
	}
	for k, v := range fields {
		if schema[k] != v {
			return "", bad
		}
	}
	return kind, nil
}

// encoding/json replaces lone escaped UTF-16 surrogates with U+FFFD. Refuse
// them instead, while allowing actual U+FFFD and correctly paired escapes.
func validSurrogates(b []byte) bool {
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
		if n >= 0xDC00 && n <= 0xDFFF {
			return false
		}
		if n < 0xD800 || n > 0xDBFF {
			continue
		}
		if i+6 >= len(b) || b[i+1] != '\\' || b[i+2] != 'u' {
			return false
		}
		low, err := strconv.ParseUint(string(b[i+3:i+7]), 16, 16)
		if err != nil || low < 0xDC00 || low > 0xDFFF {
			return false
		}
		i += 6
	}
	return true
}

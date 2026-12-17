// coglet-box-export validates local recorded answers; it does not ask questions.
package main

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"strconv"
	"strings"
	"unicode"
	"unicode/utf8"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

const (
	maxInput   = 4 << 20
	maxLine    = 16 << 10
	maxRecords = 10000
	maxOutput  = 4 << 20
	maxDepth   = 8
)

var invalid = errors.New("invalid local records")

func main() { os.Exit(run(os.Args[1:], os.Stdin, os.Stdout, os.Stderr)) }

func run(args []string, stdin io.Reader, stdout, stderr io.Writer) int {
	fail := func() int { fmt.Fprintln(stderr, "coglet-box-export: invalid input or output"); return 2 }
	if len(args) != 1 {
		return fail()
	}
	reader := stdin
	if args[0] != "-" {
		info, err := os.Stat(args[0])
		if err != nil || !info.Mode().IsRegular() || info.Size() > maxInput {
			return fail()
		}
		f, err := os.Open(args[0])
		if err != nil {
			return fail()
		}
		defer f.Close()
		info, err = f.Stat()
		if err != nil || !info.Mode().IsRegular() || info.Size() > maxInput {
			return fail()
		}
		reader = f
	}
	data, err := io.ReadAll(io.LimitReader(reader, maxInput+1))
	if err != nil || len(data) == 0 || len(data) > maxInput || !utf8.Valid(data) {
		return fail()
	}
	output, err := export(data)
	if err != nil {
		return fail()
	}
	if n, err := stdout.Write(output); err != nil || n != len(output) {
		return fail()
	}
	return 0
}

// Validate the entire bounded input and stage output before touching stdout.
func export(data []byte) ([]byte, error) {
	if len(data) == 0 || len(data) > maxInput || !utf8.Valid(data) {
		return nil, invalid
	}
	count := bytes.Count(data, []byte{'\n'})
	if data[len(data)-1] != '\n' {
		count++
	}
	if count > maxRecords {
		return nil, invalid
	}
	lines := bytes.Split(data, []byte{'\n'})
	if len(lines[len(lines)-1]) == 0 {
		lines = lines[:len(lines)-1]
	}
	seen := make(map[string]bool, len(lines))
	var output bytes.Buffer
	enc := json.NewEncoder(&output)
	enc.SetEscapeHTML(false)
	for i, line := range lines {
		size := len(line)
		if i < len(lines)-1 || data[len(data)-1] == '\n' {
			size++
		}
		if size > maxLine || !scalarEscapes(line) {
			return nil, invalid
		}
		dec := json.NewDecoder(bytes.NewReader(line))
		dec.UseNumber()
		v, err := value(dec, 0)
		if err != nil {
			return nil, invalid
		}
		if _, err := dec.Token(); err != io.EOF {
			return nil, invalid
		}
		record, err := normalize(v)
		if err != nil || seen[record.RecordID] {
			return nil, invalid
		}
		seen[record.RecordID] = true
		if err := enc.Encode(record); err != nil || output.Len() > maxOutput {
			return nil, invalid
		}
	}
	return output.Bytes(), nil
}

type reportRecord struct {
	RecordID    string   `json:"record_id"`
	Width       int64    `json:"width"`
	Height      int64    `json:"height"`
	GroundTruth [4]int64 `json:"ground_truth"`
	Prediction  any      `json:"prediction"`
}
type prediction struct {
	Status     string   `json:"status"`
	Box        [4]int64 `json:"box"`
	Confidence int64    `json:"confidence_millionths"`
}
type abstained struct {
	Status string `json:"status"`
}

func object(v any, keys ...string) (map[string]any, bool) {
	m, ok := v.(map[string]any)
	if !ok || len(m) != len(keys) {
		return nil, false
	}
	for _, k := range keys {
		if _, ok := m[k]; !ok {
			return nil, false
		}
	}
	return m, true
}
func binding(v any) (surface.BoxBinding, bool) {
	m, ok := object(v, "request_id", "question_id")
	if !ok {
		return surface.BoxBinding{}, false
	}
	r, rOK := m["request_id"].(string)
	q, qOK := m["question_id"].(string)
	return surface.BoxBinding{RequestID: r, QuestionID: q}, rOK && qOK
}
func rectangle(v any) ([4]int64, bool) {
	var result [4]int64
	a, ok := v.([]any)
	if !ok || len(a) != 4 {
		return result, false
	}
	for i := range result {
		n, ok := a[i].(int64)
		if !ok {
			return result, false
		}
		result[i] = n
	}
	return result, true
}
func pixel(a [4]int64) surface.PixelBox {
	return surface.PixelBox{Left: a[0], Top: a[1], Right: a[2], Bottom: a[3]}
}

func normalize(v any) (reportRecord, error) {
	var out reportRecord
	m, ok := object(v, "record_id", "width", "height", "coordinates", "ground_truth", "expected_binding", "answer")
	if !ok {
		return out, invalid
	}
	id, idOK := m["record_id"].(string)
	if !idOK || utf8.RuneCountInString(id) < 1 || utf8.RuneCountInString(id) > 128 || strings.TrimFunc(id, unicode.IsSpace) == "" {
		return out, invalid
	}
	for _, r := range id {
		if r < 32 || r == 127 {
			return out, invalid
		}
	}
	w, wOK := m["width"].(int64)
	h, hOK := m["height"].(int64)
	c, cOK := m["coordinates"].(string)
	b, bOK := binding(m["expected_binding"])
	if !wOK || !hOK || !cOK || !bOK {
		return out, invalid
	}
	question, err := surface.NewBoxQuestion(w, h, surface.BoxCoordinates(c), b)
	if err != nil {
		return out, invalid
	}
	truth, ok := rectangle(m["ground_truth"])
	if !ok {
		return out, invalid
	}
	// The SDK owns geometry validation for truth as well as recorded predictions.
	t := pixel(truth)
	certain := surface.Millionths(1000000)
	if _, ok := question.Select(&surface.BoxAnswer{Rectangle: &t, Confidence: &certain, Binding: b}, nil, 0).Candidate(); !ok {
		return out, invalid
	}
	out = reportRecord{RecordID: id, Width: w, Height: h, GroundTruth: truth}
	if m["answer"] == nil {
		return out, nil
	} // Explicit missing, never a decoder default.
	if a, ok := object(m["answer"], "status"); ok && a["status"] == "abstained" {
		out.Prediction = abstained{Status: "abstained"}
		return out, nil
	}
	a, ok := object(m["answer"], "status", "rectangle", "confidence_millionths", "binding")
	if !ok || a["status"] != "answered" {
		return out, invalid
	}
	box, boxOK := rectangle(a["rectangle"])
	conf, confOK := a["confidence_millionths"].(int64)
	ab, abOK := binding(a["binding"])
	if !boxOK || !confOK || !abOK {
		return out, invalid
	}
	p := pixel(box)
	confidence := surface.Millionths(conf)
	if _, ok := question.Select(&surface.BoxAnswer{Rectangle: &p, Confidence: &confidence, Binding: ab}, nil, 0).Candidate(); !ok {
		return out, invalid
	}
	out.Prediction = prediction{Status: "predicted", Box: box, Confidence: conf}
	return out, nil
}

// Token parsing rejects duplicate keys before map insertion, and keeps integers
// distinct from booleans, floats and exponents. Byte/depth limits bound work.
func value(d *json.Decoder, depth int) (any, error) {
	if depth > maxDepth {
		return nil, invalid
	}
	t, err := d.Token()
	if err != nil {
		return nil, invalid
	}
	switch t := t.(type) {
	case json.Delim:
		switch t {
		case '{':
			m := map[string]any{}
			for d.More() {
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
				v, err := value(d, depth+1)
				if err != nil {
					return nil, invalid
				}
				m[key] = v
			}
			end, err := d.Token()
			if err != nil || end != json.Delim('}') {
				return nil, invalid
			}
			return m, nil
		case '[':
			a := []any{}
			for d.More() {
				v, err := value(d, depth+1)
				if err != nil {
					return nil, invalid
				}
				a = append(a, v)
			}
			end, err := d.Token()
			if err != nil || end != json.Delim(']') {
				return nil, invalid
			}
			return a, nil
		}
	case json.Number:
		s := string(t)
		if strings.ContainsAny(s, ".eE") || len(strings.TrimPrefix(s, "-")) > 10 {
			return nil, invalid
		}
		n, err := strconv.ParseInt(s, 10, 64)
		if err != nil {
			return nil, invalid
		}
		return n, nil
	case string, nil, bool:
		return t, nil
	}
	return nil, invalid
}

// Go's JSON decoder replaces lone UTF-16 surrogates. Refuse lossy decoding;
// literal replacement characters and correctly paired escapes remain valid.
func scalarEscapes(data []byte) bool {
	inString := false
	for i := 0; i < len(data); i++ {
		if data[i] == '"' {
			inString = !inString
			continue
		}
		if !inString || data[i] != '\\' {
			continue
		}
		i++
		if i >= len(data) {
			return false
		}
		if data[i] != 'u' {
			continue
		}
		if i+4 >= len(data) {
			return false
		}
		n, err := strconv.ParseUint(string(data[i+1:i+5]), 16, 16)
		if err != nil {
			return false
		}
		i += 4
		if n >= 0xdc00 && n <= 0xdfff {
			return false
		}
		if n < 0xd800 || n > 0xdbff {
			continue
		}
		if i+6 >= len(data) || data[i+1] != '\\' || data[i+2] != 'u' {
			return false
		}
		low, err := strconv.ParseUint(string(data[i+3:i+7]), 16, 16)
		if err != nil || low < 0xdc00 || low > 0xdfff {
			return false
		}
		i += 6
	}
	return true
}

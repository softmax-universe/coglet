// coglet-plan compiles explicit local JSON files; it never calls a provider.
package main

import (
	"bytes"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"os"
	"strconv"
	"strings"
	"unicode/utf8"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

const maxFileBytes = 1 << 20
const maxDepth = 64

func main() { os.Exit(run(os.Args[1:], os.Stdout, os.Stderr)) }

func run(args []string, stdout, stderr io.Writer) int {
	fs := flag.NewFlagSet("coglet-plan", flag.ContinueOnError)
	fs.SetOutput(stderr)
	template := fs.String("template", "", "standing-template JSON file (required)")
	tail := fs.String("tail", "", "volatile-tail JSON file (required)")
	catalogConfig := fs.String("catalog-config", "", "opt-in pinned catalog JSON file")
	if err := fs.Parse(args); err != nil {
		return 2
	}
	if *template == "" || *tail == "" || fs.NArg() != 0 {
		fmt.Fprintln(stderr, "usage: coglet-plan --template FILE --tail FILE")
		return 2
	}
	fail := func(stage string) int {
		// Do not echo private prompt values, paths, or decoder tokens.
		fmt.Fprintf(stderr, "coglet-plan: invalid %s\n", stage)
		return 1
	}
	standing, err := readObject(*template, []string{"identity", "instructions", "kit", "reply_schema"})
	if err != nil {
		return fail("template")
	}
	volatile, err := readObject(*tail, []string{"observations", "events", "goals", "program"})
	if err != nil {
		return fail("tail")
	}
	identity, okI := standing["identity"].(string)
	instructions, okS := standing["instructions"].(string)
	kitValues, okK := standing["kit"].([]any)
	if !okI || !okS || !okK {
		return fail("template field types")
	}
	kit := make([]string, len(kitValues))
	for i, v := range kitValues {
		s, ok := v.(string)
		if !ok {
			return fail("template kit")
		}
		kit[i] = s
	}
	prompt := surface.PlanningPrompt{
		Identity: identity, Instructions: instructions, Kit: kit,
		ReplySchema:  planning(standing["reply_schema"]),
		Observations: planning(volatile["observations"]), Events: planning(volatile["events"]),
		Goals: planning(volatile["goals"]), Program: planning(volatile["program"]),
	}
	// The opt-in path uses the same SDK serializer and two-key envelope.
	var input map[string]string
	catalogMode := false
	fs.Visit(func(f *flag.Flag) {
		if f.Name == "catalog-config" {
			catalogMode = true
		}
	})
	if catalogMode {
		input, err = catalogInput(*catalogConfig, prompt)
		if err != nil {
			return fail("catalog config")
		}
	} else {
		input = prompt.GatewayInput()
	}
	var output bytes.Buffer
	enc := json.NewEncoder(&output)
	enc.SetEscapeHTML(false)
	if err := enc.Encode(input); err != nil {
		return fail("output")
	}
	if n, err := stdout.Write(output.Bytes()); err != nil || n != output.Len() {
		return fail("output write")
	}
	return 0
}

func readObject(path string, fields []string) (map[string]any, error) {
	// Refuse directories/devices/pipes, including stdin, rather than waiting on
	// an unbounded stream. The opened descriptor is checked again before reading.
	info, err := os.Stat(path)
	if err != nil {
		return nil, err
	}
	if !info.Mode().IsRegular() {
		return nil, errors.New("not a regular file")
	}
	f, err := os.Open(path)
	if err != nil {
		return nil, err
	}
	defer f.Close()
	info, err = f.Stat()
	if err != nil {
		return nil, err
	}
	if !info.Mode().IsRegular() || info.Size() > maxFileBytes {
		return nil, errors.New("file limit")
	}
	data, err := io.ReadAll(io.LimitReader(f, maxFileBytes+1))
	if err != nil {
		return nil, err
	}
	if len(data) > maxFileBytes || !utf8.Valid(data) || !validEscapedUnicode(data) {
		return nil, errors.New("file encoding or limit")
	}
	dec := json.NewDecoder(bytes.NewReader(data))
	dec.UseNumber()
	value, err := parseValue(dec, 0)
	if err != nil {
		return nil, err
	}
	if _, err := dec.Token(); err != io.EOF {
		return nil, errors.New("trailing JSON")
	}
	obj, ok := value.(map[string]any)
	if !ok || len(obj) != len(fields) {
		return nil, errors.New("object fields")
	}
	for _, key := range fields {
		if _, ok := obj[key]; !ok {
			return nil, errors.New("object fields")
		}
	}
	return obj, nil
}

// Token parsing retains number lexemes and checks every object before map
// insertion, so duplicate keys (even escaped aliases) cannot disappear.
func parseValue(dec *json.Decoder, depth int) (any, error) {
	if depth > maxDepth {
		return nil, errors.New("nesting limit")
	}
	token, err := dec.Token()
	if err != nil {
		return nil, err
	}
	switch v := token.(type) {
	case json.Delim:
		switch v {
		case '{':
			obj := make(map[string]any)
			for dec.More() {
				keyToken, err := dec.Token()
				if err != nil {
					return nil, err
				}
				key, ok := keyToken.(string)
				if !ok {
					return nil, errors.New("object key")
				}
				if _, exists := obj[key]; exists {
					return nil, errors.New("duplicate key")
				}
				child, err := parseValue(dec, depth+1)
				if err != nil {
					return nil, err
				}
				obj[key] = child
			}
			end, err := dec.Token()
			if err != nil || end != json.Delim('}') {
				return nil, errors.New("object end")
			}
			return obj, nil
		case '[':
			arr := make([]any, 0)
			for dec.More() {
				child, err := parseValue(dec, depth+1)
				if err != nil {
					return nil, err
				}
				arr = append(arr, child)
			}
			end, err := dec.Token()
			if err != nil || end != json.Delim(']') {
				return nil, errors.New("array end")
			}
			return arr, nil
		}
	case json.Number:
		// Shared PlanningJSON subset: decimal signed Int64, never floats/exponents.
		if strings.ContainsAny(string(v), ".eE") {
			return nil, errors.New("noninteger")
		}
		n, err := strconv.ParseInt(string(v), 10, 64)
		return n, err
	case nil, bool, string:
		return v, nil
	}
	return nil, errors.New("JSON value")
}

// encoding/json replaces unpaired UTF-16 escapes with U+FFFD. Refuse that
// lossy input, while allowing explicit U+FFFD and valid surrogate pairs.
// JSON syntax itself is checked by the decoder above.
func validEscapedUnicode(data []byte) bool {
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

func planning(value any) surface.PlanningJSON {
	switch v := value.(type) {
	case nil:
		return surface.PlanningNull()
	case bool:
		return surface.PlanningBool(v)
	case int64:
		return surface.PlanningInt(v)
	case string:
		return surface.PlanningString(v)
	case []any:
		items := make([]surface.PlanningJSON, len(v))
		for i, child := range v {
			items[i] = planning(child)
		}
		return surface.PlanningArray(items...)
	case map[string]any:
		fields := make(map[string]surface.PlanningJSON, len(v))
		for key, child := range v {
			fields[key] = planning(child)
		}
		return surface.PlanningObject(fields)
	default:
		panic("unvalidated planning value")
	}
}

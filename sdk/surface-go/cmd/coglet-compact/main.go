// coglet-compact is a caller-operated, offline CompactingPrompt batch driver.
package main

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"reflect"
	"strconv"
	"strings"
	"unicode/utf8"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

const (
	maxInput      = 1 << 20
	maxOutput     = 8 << 20
	maxOperations = 64
	maxValues     = 4096
	maxDepth      = 16
)

var refused = errors.New("coglet-compact: refused request")

type initial struct {
	Prefix         string `json:"prefix"`
	CutBytes       int    `json:"cut_bytes"`
	NowMS          uint64 `json:"now_ms"`
	ExpiresMS      uint64 `json:"expires_ms"`
	HardCeilingBPS uint16 `json:"hard_ceiling_bps"`
	StableSystem   string `json:"stable_system"`
	InputByteLimit int    `json:"input_byte_limit"`
}
type operation struct {
	Type      string                   `json:"type"`
	NowMS     uint64                   `json:"now_ms"`
	Summary   *surface.PrefixSummary   `json:"summary,omitempty"`
	ExpiresMS *uint64                  `json:"expires_ms,omitempty"`
	Occupancy *surface.PrefixOccupancy `json:"occupancy,omitempty"`
	UserTail  *string                  `json:"user_tail,omitempty"`
}
type request struct {
	Initial    *initial                          `json:"initial,omitempty"`
	Snapshot   *surface.CompactingPromptSnapshot `json:"snapshot,omitempty"`
	Operations []operation                       `json:"operations"`
}
type result struct {
	Status       string            `json:"status"`
	GatewayInput map[string]string `json:"gateway_input,omitempty"`
}
type response struct {
	Results  []result                         `json:"results"`
	Snapshot surface.CompactingPromptSnapshot `json:"snapshot"`
	Binding  surface.PrefixBinding            `json:"binding"`
}

// encoding/json replaces invalid UTF-8 and unpaired surrogate escapes. Reject
// both before decoding, rather than silently changing caller-selected bytes.
func validStrings(b []byte) bool {
	if !utf8.Valid(b) {
		return false
	}
	for i := 0; i < len(b); i++ {
		if b[i] != '"' {
			continue
		}
		i++
		for ; i < len(b) && b[i] != '"'; i++ {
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
			if n < 0xd800 || n > 0xdbff {
				continue
			}
			if i+6 >= len(b) || b[i+1] != '\\' || b[i+2] != 'u' {
				return false
			}
			low, err := strconv.ParseUint(string(b[i+3:i+7]), 16, 16)
			if err != nil || low < 0xdc00 || low > 0xdfff {
				return false
			}
			i += 6
		}
	}
	return true
}

// A bounded token walk detects duplicate decoded keys at every level before
// typed decoding. It also rejects unknown/case-folded fields and missing fields.
func value(d *json.Decoder, t reflect.Type, depth int, count *int, nullable bool) error {
	*count++
	if depth > maxDepth || *count > maxValues {
		return refused
	}
	tok, err := d.Token()
	if err != nil {
		return refused
	}
	if tok == nil {
		if nullable {
			return nil
		}
		return refused
	}
	if t.Kind() == reflect.Pointer {
		t = t.Elem()
	}
	switch t.Kind() {
	case reflect.Struct:
		if tok != json.Delim('{') {
			return refused
		}
		fields := map[string]reflect.StructField{}
		required := map[string]bool{}
		for i := 0; i < t.NumField(); i++ {
			f := t.Field(i)
			tag := strings.Split(f.Tag.Get("json"), ",")
			name := tag[0]
			if name == "" {
				name = f.Name
			}
			fields[name] = f
			if len(tag) < 2 || tag[1] != "omitempty" {
				required[name] = true
			}
		}
		seen := map[string]bool{}
		for d.More() {
			key, err := d.Token()
			if err != nil {
				return refused
			}
			name, ok := key.(string)
			f, known := fields[name]
			if !ok || !known || seen[name] {
				return refused
			}
			seen[name] = true
			if err := value(d, f.Type, depth+1, count, t == reflect.TypeOf(surface.PrefixCompactionSnapshot{}) && name == "Staged"); err != nil {
				return err
			}
		}
		for name := range required {
			if !seen[name] {
				return refused
			}
		}
		end, err := d.Token()
		if err != nil || end != json.Delim('}') {
			return refused
		}
	case reflect.Slice:
		if tok != json.Delim('[') {
			return refused
		}
		n := 0
		for d.More() {
			n++
			if n > maxOperations {
				return refused
			}
			if err := value(d, t.Elem(), depth+1, count, false); err != nil {
				return err
			}
		}
		end, err := d.Token()
		if err != nil || end != json.Delim(']') {
			return refused
		}
	case reflect.String:
		if _, ok := tok.(string); !ok {
			return refused
		}
	case reflect.Int, reflect.Uint16, reflect.Uint32, reflect.Uint64:
		if _, ok := tok.(json.Number); !ok {
			return refused
		}
	default:
		return refused
	}
	return nil
}

func execute(in io.Reader) ([]byte, error) {
	b, err := io.ReadAll(io.LimitReader(in, maxInput+1))
	if err != nil || len(b) > maxInput || !validStrings(b) {
		return nil, refused
	}
	d := json.NewDecoder(bytes.NewReader(b))
	d.UseNumber()
	count := 0
	if err := value(d, reflect.TypeOf(request{}), 0, &count, false); err != nil {
		return nil, refused
	}
	if _, err := d.Token(); err != io.EOF {
		return nil, refused
	}
	var req request
	if err := json.Unmarshal(b, &req); err != nil {
		return nil, refused
	}
	if (req.Initial == nil) == (req.Snapshot == nil) || len(req.Operations) > maxOperations {
		return nil, refused
	}
	var p surface.CompactingPrompt
	if req.Initial != nil {
		c := req.Initial
		var controller surface.PrefixCompaction
		controller, err = surface.NewPrefixCompaction(c.Prefix, c.CutBytes, c.NowMS, c.ExpiresMS, c.HardCeilingBPS)
		if err == nil {
			p, err = surface.NewCompactingPrompt(controller, c.StableSystem, c.InputByteLimit)
		}
	} else {
		p, err = surface.RestoreCompactingPrompt(*req.Snapshot)
	}
	if err != nil {
		return nil, refused
	}
	out := response{Results: make([]result, 0, len(req.Operations))}
	// Nothing is published until every operation and the final encoding succeeds.
	for _, op := range req.Operations {
		r := result{}
		switch op.Type {
		case "stage":
			if op.Summary == nil || op.ExpiresMS != nil || op.Occupancy != nil || op.UserTail != nil {
				return nil, refused
			}
			err = p.Stage(op.NowMS, *op.Summary)
			r.Status = "staged"
		case "set_expiry":
			if op.ExpiresMS == nil || op.Summary != nil || op.Occupancy != nil || op.UserTail != nil {
				return nil, refused
			}
			err = p.SetExpiry(op.NowMS, *op.ExpiresMS)
			r.Status = "expiry_set"
		case "assemble":
			if op.Occupancy == nil || op.UserTail == nil || op.Summary != nil || op.ExpiresMS != nil {
				return nil, refused
			}
			var a surface.CompactingPromptAssembly
			a, err = p.Assemble(op.NowMS, *op.Occupancy, *op.UserTail)
			switch a.Decision {
			case surface.PrefixCompactionPreserved:
				r.Status = "preserved"
			case surface.PrefixCompactionActivated:
				r.Status = "activated"
			case surface.PrefixCompactionNeedsSummary:
				r.Status = "needs_summary"
			default:
				return nil, refused
			}
			r.GatewayInput = a.GatewayInput()
		default:
			return nil, refused
		}
		if err != nil {
			return nil, refused
		}
		out.Results = append(out.Results, r)
		// Bound aggregate publication before accumulating the next operation. Each
		// individual assembly is already bounded by the SDK's combined byte budget.
		encoded, err := json.Marshal(out.Results)
		if err != nil || len(encoded) > maxOutput {
			return nil, refused
		}
	}
	out.Snapshot, out.Binding = p.Snapshot(), p.Binding()
	encoded, err := json.Marshal(out)
	if err != nil || len(encoded)+1 > maxOutput {
		return nil, refused
	}
	return append(encoded, '\n'), nil
}

func main() {
	if len(os.Args) != 1 {
		fmt.Fprintln(os.Stderr, refused)
		os.Exit(1)
	}
	out, err := execute(os.Stdin)
	if err != nil {
		fmt.Fprintln(os.Stderr, refused)
		os.Exit(1)
	}
	if _, err := os.Stdout.Write(out); err != nil {
		fmt.Fprintln(os.Stderr, "coglet-compact: output failed")
		os.Exit(1)
	}
}

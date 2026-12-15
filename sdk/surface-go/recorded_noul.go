package surface

import (
	"bytes"
	"encoding/json"
	"io"
	"strconv"
	"unicode/utf8"
)

// ScreenRecordedNoul selects a named Noul from the existing coglet-llm
// decide::Journal.replay_bytes result JSON and delegates raw P(true) screening
// to ScreenNoul. It accepts no provider response, request envelope or new wire
// format. All answers and usage must be structurally valid; refusal never
// exposes a partial answer. Other answers are not validated against a request.
//
// Invalid threshold and backend error retain ScreenNoul's precedence. Negative
// means skip; uncertain and malformed mean caller-owned fallback; only proceed
// recommends considering a downstream call. No callbacks, IO or effects occur.
//
// There is NO request ID in these bytes. The caller owns original-request
// correlation, freshness, legality, grants and safety before any use. Parsing
// does not authenticate the record or authorize spend. Inputs are not modified
// or retained and must not be concurrently mutated during the call.
func ScreenRecordedNoul(recorded []byte, question string, backendErr error, threshold Millionths) NoulScreenDecision {
	if !threshold.valid() || backendErr != nil {
		return ScreenNoul(nil, backendErr, threshold)
	}
	malformed := func() NoulScreenDecision { return ScreenNoul(nil, nil, threshold) }
	if len(recorded) == 0 || len(recorded) > 1_048_576 || !noulRecordedUTF8(recorded) ||
		question == "" || len(question) > 256 || !utf8.ValidString(question) {
		return malformed()
	}
	// Token decoding preserves integer lexemes and detects escaped duplicate keys
	// before a map could collapse them. Bounds apply before recursive allocation.
	d := json.NewDecoder(bytes.NewReader(recorded))
	d.UseNumber()
	objects := 0
	root, ok := noulRecordedObject(d, 0, &objects)
	if !ok {
		return malformed()
	}
	if _, err := d.Token(); err != io.EOF {
		return malformed()
	}
	if !noulRecordedFields(root, "answers", "usage") {
		return malformed()
	}
	usage, ok := root["usage"].(map[string]any)
	if !ok || !noulRecordedFields(usage, "input_tokens", "cost_microunits") {
		return malformed()
	}
	for _, v := range usage {
		if _, ok := noulRecordedUint(v); !ok {
			return malformed()
		}
	}
	answers, ok := root["answers"].(map[string]any)
	if !ok || len(answers) == 0 || len(answers) > 32 {
		return malformed()
	}
	var selected Millionths
	found := false
	for name, value := range answers {
		if name == "" || len(name) > 256 {
			return malformed()
		}
		a, ok := value.(map[string]any)
		if !ok || !noulRecordedAnswer(a) {
			return malformed()
		}
		if name == question {
			if a["kind"] != "noul" {
				return malformed()
			}
			selected, _ = noulRecordedProbability(a["noul"])
			found = true
		}
	}
	if !found {
		return malformed()
	}
	return ScreenNoul(&selected, nil, threshold)
}

func noulRecordedFields(m map[string]any, fields ...string) bool {
	if len(m) != len(fields) {
		return false
	}
	for _, f := range fields {
		if _, ok := m[f]; !ok {
			return false
		}
	}
	return true
}

func noulRecordedUint(v any) (uint64, bool) {
	n, ok := v.(json.Number)
	if !ok {
		return 0, false
	}
	u, err := strconv.ParseUint(string(n), 10, 64)
	return u, err == nil
}

func noulRecordedProbability(v any) (Millionths, bool) {
	u, ok := noulRecordedUint(v)
	if !ok || u > uint64(probabilityScale) {
		return 0, false
	}
	return Millionths(u), true
}

func noulRecordedAnswer(a map[string]any) bool {
	kind, ok := a["kind"].(string)
	if !ok {
		return false
	}
	if kind == "noul" {
		_, ok := noulRecordedProbability(a["noul"])
		return ok && noulRecordedFields(a, "kind", "noul")
	}
	if kind != "choice" && kind != "score" {
		return false
	}
	field := "choice"
	if kind == "score" {
		field = "score"
	}
	if !noulRecordedFields(a, "kind", field, "probabilities", "confidence") {
		return false
	}
	if _, ok := noulRecordedProbability(a["confidence"]); !ok {
		return false
	}
	probs, ok := a["probabilities"].(map[string]any)
	if !ok || len(probs) < 2 || len(probs) > 255 {
		return false
	}
	var sum Millionths
	for label, value := range probs {
		if label == "" {
			return false
		}
		p, ok := noulRecordedProbability(value)
		if !ok {
			return false
		}
		sum += p
	}
	if sum != probabilityScale {
		return false
	}
	if kind == "choice" {
		label, ok := a["choice"].(string)
		_, offered := probs[label]
		return ok && offered
	}
	score, ok := noulRecordedUint(a["score"])
	if !ok || score >= uint64(len(probs)) {
		return false
	}
	return true
}

// Only objects, strings and number tokens occur in host results. A fixed small
// depth and object/field caps bound work even for hostile nested unused answers.
func noulRecordedObject(d *json.Decoder, depth int, objects *int) (map[string]any, bool) {
	tok, err := d.Token()
	if err != nil || tok != json.Delim('{') {
		return nil, false
	}
	return noulRecordedOpenObject(d, depth, objects)
}

func noulRecordedOpenObject(d *json.Decoder, depth int, objects *int) (map[string]any, bool) {
	if depth > 4 || *objects >= 67 {
		return nil, false
	}
	*objects++
	out := make(map[string]any)
	for d.More() {
		if len(out) >= 255 {
			return nil, false
		}
		tok, err := d.Token()
		key, ok := tok.(string)
		if err != nil || !ok || !noulRecordedString(key) {
			return nil, false
		}
		if _, duplicate := out[key]; duplicate {
			return nil, false
		}
		tok, err = d.Token()
		if err != nil {
			return nil, false
		}
		switch v := tok.(type) {
		case json.Delim:
			if v != '{' {
				return nil, false
			}
			child, ok := noulRecordedOpenObject(d, depth+1, objects)
			if !ok {
				return nil, false
			}
			out[key] = child
		case string:
			if !noulRecordedString(v) {
				return nil, false
			}
			out[key] = v
		case json.Number:
			out[key] = v
		default:
			return nil, false
		}
	}
	tok, err := d.Token()
	return out, err == nil && tok == json.Delim('}')
}

func noulRecordedString(s string) bool {
	return len(s) <= 1024
}

// Reject invalid UTF-16 escapes before encoding/json can replace them. Escaped
// backslashes are skipped, so a literal "\\ud800" remains ordinary text.
func noulRecordedUTF8(raw []byte) bool {
	if !utf8.Valid(raw) {
		return false
	}
	unit := func(i int) (uint64, bool) {
		if i+6 > len(raw) || raw[i] != '\\' || raw[i+1] != 'u' {
			return 0, false
		}
		n, err := strconv.ParseUint(string(raw[i+2:i+6]), 16, 16)
		return n, err == nil
	}
	for i := 0; i < len(raw); i++ {
		if raw[i] != '\\' {
			continue
		}
		if i+1 >= len(raw) {
			return false
		}
		if raw[i+1] != 'u' {
			i++
			continue
		}
		n, ok := unit(i)
		if !ok || n >= 0xdc00 && n <= 0xdfff {
			return false
		}
		if n >= 0xd800 && n <= 0xdbff {
			low, ok := unit(i + 6)
			if !ok || low < 0xdc00 || low > 0xdfff {
				return false
			}
			i += 6
		}
		i += 5
	}
	return true
}

package surface

import (
	"bytes"
	"encoding/json"
	"fmt"
	"io"
	"unicode/utf8"
)

// SelectRecordedChoice consumes the existing coglet-llm decide::Journal result
// JSON (result_json/replay_bytes), for a request containing exactly one Choice
// question named question. It is not a provider response or a new wire type.
// Multi-question results are deliberately refused, not partially validated.
//
// The host records exact integer millionths, already quantized by the backend.
// No floating-point conversion, normalization, rounding or sum tolerance is
// applied here. Full menu/distribution validation and routing reuse Select.
// A malformed recording exposes no candidate. Backend errors and invalid
// menu/threshold retain Select's precedence. Inputs are never changed; callers
// must not mutate them concurrently. No IO, callbacks, retries or effects occur.
//
// Recorded bytes and question names confer no freshness, legality or authority.
// The caller must bind the original request/recording and recheck current
// legality, grants and effect checks before using the selected caller-owned value.
func (m DecisionMenu[T]) SelectRecordedChoice(recorded []byte, question string, backendErr error, threshold Millionths) Selection[T] {
	if len(m.candidates) < 2 || len(m.candidates) > 255 || !threshold.valid() || backendErr != nil {
		return m.Select(nil, backendErr, threshold)
	}
	invalid := Selection[T]{reason: DecisionInvalidAnswer}
	if question == "" || len(question) > 256 || !utf8.ValidString(question) || len(recorded) > 1_048_576 || !recordedJSONStringsValid(recorded) {
		return invalid
	}
	root, err := recordedObject(recorded, "answers", "usage")
	if err != nil {
		return invalid
	}
	answers, err := recordedObject(root["answers"], question)
	if err != nil {
		return invalid
	}
	a, err := recordedObject(answers[question], "kind", "choice", "probabilities", "confidence")
	if err != nil {
		return invalid
	}
	var kind, choice string
	if json.Unmarshal(a["kind"], &kind) != nil || kind != "choice" || json.Unmarshal(a["choice"], &choice) != nil || bytes.Equal(a["choice"], []byte("null")) {
		return invalid
	}
	// Match the host's u64 usage fields, even though routing does not use them.
	usage, err := recordedObject(root["usage"], "input_tokens", "cost_microunits")
	if err != nil {
		return invalid
	}
	for _, raw := range usage {
		var n uint64
		if bytes.Equal(raw, []byte("null")) || json.Unmarshal(raw, &n) != nil {
			return invalid
		}
	}
	probs, err := recordedObject(a["probabilities"], m.Labels()...)
	if err != nil {
		return invalid
	}
	answer := ChoiceAnswer{Choice: choice, Probabilities: make(map[string]Millionths, len(probs))}
	for label, raw := range probs {
		p, ok := recordedProbability(raw)
		if !ok {
			return invalid
		}
		answer.Probabilities[label] = p
	}
	confidence, ok := recordedProbability(a["confidence"])
	if !ok {
		return invalid
	}
	answer.Confidence = confidence
	return m.Select(&answer, nil, threshold)
}

func recordedProbability(raw json.RawMessage) (Millionths, bool) {
	var p uint32
	if bytes.Equal(raw, []byte("null")) || json.Unmarshal(raw, &p) != nil || p > uint32(probabilityScale) {
		return 0, false
	}
	return Millionths(p), true
}

// Decode an exact object without silently collapsing duplicate keys (including
// equivalent escaped keys). All nesting we accept is checked by this helper.
func recordedObject(raw []byte, keys ...string) (map[string]json.RawMessage, error) {
	d := json.NewDecoder(bytes.NewReader(raw))
	tok, err := d.Token()
	if err != nil || tok != json.Delim('{') {
		return nil, fmt.Errorf("expected object")
	}
	out := make(map[string]json.RawMessage, len(keys))
	for d.More() {
		tok, err = d.Token()
		if err != nil {
			return nil, err
		}
		key, ok := tok.(string)
		if !ok || out[key] != nil {
			return nil, fmt.Errorf("invalid or duplicate key")
		}
		var value json.RawMessage
		if err = d.Decode(&value); err != nil {
			return nil, err
		}
		out[key] = value
	}
	if _, err = d.Token(); err != nil {
		return nil, err
	}
	if _, err = d.Token(); err != io.EOF {
		return nil, fmt.Errorf("trailing JSON")
	}
	if len(out) != len(keys) {
		return nil, fmt.Errorf("wrong fields")
	}
	for _, key := range keys {
		if out[key] == nil {
			return nil, fmt.Errorf("missing field")
		}
	}
	return out, nil
}

// encoding/json replaces malformed UTF-8 and unpaired UTF-16 escapes with U+FFFD;
// serde_json rejects them. Do not let malformed labels alias a legal U+FFFD label.
// JSON syntax is subsequently checked by recordedObject.
func recordedJSONStringsValid(raw []byte) bool {
	if !utf8.Valid(raw) {
		return false
	}
	hex := func(b byte) int {
		switch {
		case b >= '0' && b <= '9':
			return int(b - '0')
		case b >= 'a' && b <= 'f':
			return int(b-'a') + 10
		case b >= 'A' && b <= 'F':
			return int(b-'A') + 10
		}
		return -1
	}
	unit := func(i int) int {
		if i+6 > len(raw) || raw[i] != '\\' || raw[i+1] != 'u' {
			return -1
		}
		n := 0
		for _, b := range raw[i+2 : i+6] {
			h := hex(b)
			if h < 0 {
				return -1
			}
			n = n*16 + h
		}
		return n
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
		n := unit(i)
		if n < 0 || n >= 0xdc00 && n <= 0xdfff {
			return false
		}
		if n >= 0xd800 && n <= 0xdbff {
			low := unit(i + 6)
			if low < 0xdc00 || low > 0xdfff {
				return false
			}
			i += 6
		}
		i += 5
	}
	return true
}

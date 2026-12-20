package surface

import (
	"bytes"
	"encoding/json"
	"fmt"
	"io"
	"strconv"
	"unicode/utf8"
)

// RecordedScoreMaxBytes is a local offline-reader limit, not a wire/ABI limit.
const RecordedScoreMaxBytes = 1 << 20

// SelectRecordedScore consumes caller-supplied host result_json bytes, selects
// the named Score answer, then delegates to Select. It performs no I/O, provider
// calls, discovery or effects. The host result has no request ID: the caller
// must correlate the original request/ordered scale and check freshness,
// legality, consent and grants independently. Inputs must not be concurrently
// mutated. No input references are retained or changed.
//
// Invalid/missing/malformed results use DecisionInvalidAnswer. Existing Select
// precedence applies: invalid scale, invalid threshold, then backend failure.
// Local bounds: 1 MiB, 64 answers, 255 members/object, 8 object levels,
// 65536 values, 1024 UTF-8 bytes per decoded key/string. Arrays are not host
// result values. Unknown fields in the envelope, usage or selected answer
// refuse; unrelated answers are only structurally checked (never routed).
func (s ScoreScale) SelectRecordedScore(result []byte, name string, backendErr error, threshold Millionths) ScoreSelection {
	if len(s.levels) < 2 || len(s.levels) > 255 || !threshold.valid() || backendErr != nil {
		return s.Select(nil, backendErr, threshold)
	}
	invalid := func() ScoreSelection { return s.Select(nil, nil, threshold) }
	if name == "" || len(name) > 1024 || !utf8.ValidString(name) ||
		len(result) == 0 || len(result) > RecordedScoreMaxBytes || !recordedScoreStrings(result) {
		return invalid()
	}
	d := json.NewDecoder(bytes.NewReader(result))
	d.UseNumber()
	budget := 65536
	v, err := recordedScoreValue(d, 0, &budget)
	if err != nil {
		return invalid()
	}
	if _, err = d.Token(); err != io.EOF {
		return invalid()
	}
	root, ok := v.(map[string]any)
	if !ok || !recordedScoreFields(root, "answers", "usage") {
		return invalid()
	}
	answers, ok := root["answers"].(map[string]any)
	if !ok || len(answers) == 0 || len(answers) > 64 {
		return invalid()
	}
	usage, ok := root["usage"].(map[string]any)
	if !ok || !recordedScoreFields(usage, "input_tokens", "cost_microunits") {
		return invalid()
	}
	for _, key := range []string{"input_tokens", "cost_microunits"} {
		if _, ok := recordedScoreUint(usage[key], ^uint64(0)); !ok {
			return invalid()
		}
	}
	a, ok := answers[name].(map[string]any)
	if !ok || !recordedScoreFields(a, "kind", "score", "probabilities", "confidence") || a["kind"] != "score" {
		return invalid()
	}
	score, ok := recordedScoreUint(a["score"], 254)
	if !ok {
		return invalid()
	}
	confidence, ok := recordedScoreUint(a["confidence"], 1000000)
	if !ok {
		return invalid()
	}
	probs, ok := a["probabilities"].(map[string]any)
	if !ok || len(probs) != len(s.levels) {
		return invalid()
	}
	answer := ScoreAnswer{Score: int(score), Confidence: Millionths(confidence), Probabilities: make(map[string]Millionths, len(s.levels))}
	for _, label := range s.levels {
		p, ok := recordedScoreUint(probs[label], 1000000)
		if !ok {
			return invalid()
		}
		answer.Probabilities[label] = Millionths(p)
	}
	return s.Select(&answer, nil, threshold)
}

func recordedScoreFields(m map[string]any, keys ...string) bool {
	if len(m) != len(keys) {
		return false
	}
	for _, k := range keys {
		if _, ok := m[k]; !ok {
			return false
		}
	}
	return true
}

func recordedScoreUint(v any, max uint64) (uint64, bool) {
	n, ok := v.(json.Number)
	if !ok || len(n) == 0 {
		return 0, false
	}
	for _, c := range n {
		if c < '0' || c > '9' {
			return 0, false
		}
	}
	u, err := strconv.ParseUint(string(n), 10, 64)
	return u, err == nil && u <= max
}

// Walk tokens rather than unmarshaling maps: duplicate (including escaped)
// keys must refuse before a later value could overwrite them.
func recordedScoreValue(d *json.Decoder, depth int, budget *int) (any, error) {
	if depth > 8 || *budget <= 0 {
		return nil, fmt.Errorf("recorded score value limit")
	}
	*budget--
	t, err := d.Token()
	if err != nil {
		return nil, err
	}
	if t == json.Delim('{') {
		m := make(map[string]any)
		for d.More() {
			if len(m) >= 255 {
				return nil, fmt.Errorf("recorded score object limit")
			}
			key, err := d.Token()
			k, ok := key.(string)
			if err != nil || !ok || k == "" || len(k) > 1024 {
				return nil, fmt.Errorf("recorded score key")
			}
			if _, exists := m[k]; exists {
				return nil, fmt.Errorf("recorded score duplicate key")
			}
			v, err := recordedScoreValue(d, depth+1, budget)
			if err != nil {
				return nil, err
			}
			m[k] = v
		}
		end, err := d.Token()
		if err != nil || end != json.Delim('}') {
			return nil, fmt.Errorf("recorded score object end")
		}
		return m, nil
	}
	switch v := t.(type) {
	case string:
		if len(v) <= 1024 {
			return v, nil
		}
	case json.Number:
		// All numbers in the host serializer are unsigned integers, even in
		// unrelated answers. Do not round through float64 or accept 1e0/1.0.
		if _, ok := recordedScoreUint(v, ^uint64(0)); ok {
			return v, nil
		}
	}
	return nil, fmt.Errorf("recorded score scalar")
}

// Bound encoded strings before Decoder allocates tokens, and refuse invalid
// UTF-8/unpaired surrogates rather than allowing encoding/json replacement.
func recordedScoreStrings(b []byte) bool {
	if !utf8.Valid(b) {
		return false
	}
	for i := 0; i < len(b); i++ {
		if b[i] != '"' {
			continue
		}
		start := i
		for i++; i < len(b) && b[i] != '"'; i++ {
			if i-start > 6144 {
				return false
			}
			if b[i] != '\\' {
				continue
			}
			i++
			if i >= len(b) {
				return false
			}
			if b[i] == 'u' {
				if i+4 >= len(b) {
					return false
				}
				u, err := strconv.ParseUint(string(b[i+1:i+5]), 16, 16)
				if err != nil {
					return false
				}
				i += 4
				if u >= 0xD800 && u <= 0xDBFF {
					if i+6 >= len(b) || b[i+1] != '\\' || b[i+2] != 'u' {
						return false
					}
					low, err := strconv.ParseUint(string(b[i+3:i+7]), 16, 16)
					if err != nil || low < 0xDC00 || low > 0xDFFF {
						return false
					}
					i += 6
				} else if u >= 0xDC00 && u <= 0xDFFF {
					return false
				}
			}
		}
		if i >= len(b) || i-start-1 > 6144 {
			return false
		}
	}
	return true
}

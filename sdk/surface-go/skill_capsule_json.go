package surface

import (
	"bytes"
	"crypto/sha256"
	"encoding/json"
	"fmt"
	"io"
	"math"
	"sort"
	"strconv"
	"strings"
	"unicode/utf16"
	"unicode/utf8"
)

func capsuleClone(v any) any {
	switch x := v.(type) {
	case map[string]any:
		m := map[string]any{}
		for k, v := range x {
			m[k] = capsuleClone(v)
		}
		return m
	case []any:
		a := make([]any, len(x))
		for i, v := range x {
			a[i] = capsuleClone(v)
		}
		return a
	default:
		return v
	}
}
func capsuleEqual(a, b any) bool { return capsuleCanonical(a) == capsuleCanonical(b) }
func capsuleDigest(v any) string {
	return fmt.Sprintf("sha256:%x", sha256.Sum256([]byte(capsuleCanonical(v))))
}
func capsuleString(s string) string { return string(appendJSONString(nil, s)) }

// Canonical JSON follows the Node helper: sorted UTF-16 keys and JSON number
// spelling. Hashes are content identities only, never signature verification.
func capsuleCanonical(v any) string {
	switch x := v.(type) {
	case nil:
		return "null"
	case bool:
		return strconv.FormatBool(x)
	case string:
		return capsuleString(x)
	case float64:
		if x == 0 {
			return "0"
		}
		if math.Abs(x) >= 1e-6 && math.Abs(x) < 1e21 {
			return strconv.FormatFloat(x, 'f', -1, 64)
		}
		s := strconv.FormatFloat(x, 'e', -1, 64)
		parts := strings.Split(s, "e")
		exp, _ := strconv.Atoi(parts[1])
		sign := ""
		if exp >= 0 {
			sign = "+"
		}
		return parts[0] + "e" + sign + strconv.Itoa(exp)
	case []any:
		a := make([]string, len(x))
		for i, v := range x {
			a[i] = capsuleCanonical(v)
		}
		return "[" + strings.Join(a, ",") + "]"
	case map[string]any:
		keys := make([]string, 0, len(x))
		for k := range x {
			keys = append(keys, k)
		}
		sort.Slice(keys, func(i, j int) bool {
			a, b := utf16.Encode([]rune(keys[i])), utf16.Encode([]rune(keys[j]))
			for n := 0; n < len(a) && n < len(b); n++ {
				if a[n] != b[n] {
					return a[n] < b[n]
				}
			}
			return len(a) < len(b)
		})
		a := make([]string, 0, len(x))
		for _, k := range keys {
			a = append(a, capsuleString(k)+":"+capsuleCanonical(x[k]))
		}
		return "{" + strings.Join(a, ",") + "}"
	}
	panic("non-JSON capsule value")
}

// Token parsing rejects duplicates before maps can silently erase them. The
// shared SDK Unicode checker rejects invalid UTF-8 and unpaired JSON surrogates.
func capsuleDecode(data []byte) (any, error) {
	if len(data) > skillCapsuleMaxBytes || !utf8.Valid(data) || !recordedJSONStringsValid(data) {
		return nil, capsuleError()
	}
	d := json.NewDecoder(bytes.NewReader(data))
	var read func(int) (any, error)
	read = func(depth int) (any, error) {
		if depth > 128 {
			return nil, capsuleError()
		}
		token, e := d.Token()
		if e != nil {
			return nil, capsuleError()
		}
		if delim, ok := token.(json.Delim); ok {
			switch delim {
			case '{':
				m := map[string]any{}
				for d.More() {
					t, e := d.Token()
					if e != nil {
						return nil, capsuleError()
					}
					k, ok := t.(string)
					if !ok {
						return nil, capsuleError()
					}
					if _, exists := m[k]; exists {
						return nil, capsuleError()
					}
					v, e := read(depth + 1)
					if e != nil {
						return nil, e
					}
					m[k] = v
				}
				end, e := d.Token()
				if e != nil || end != json.Delim('}') {
					return nil, capsuleError()
				}
				return m, nil
			case '[':
				a := []any{}
				for d.More() {
					v, e := read(depth + 1)
					if e != nil {
						return nil, e
					}
					a = append(a, v)
				}
				end, e := d.Token()
				if e != nil || end != json.Delim(']') {
					return nil, capsuleError()
				}
				return a, nil
			default:
				return nil, capsuleError()
			}
		}
		return token, nil
	}
	v, e := read(0)
	if e != nil {
		return nil, e
	}
	if len(capsuleCanonical(v)) > skillCapsuleMaxBytes {
		return nil, capsuleError()
	}
	if _, e = d.Token(); e != io.EOF {
		return nil, capsuleError()
	}
	return v, nil
}

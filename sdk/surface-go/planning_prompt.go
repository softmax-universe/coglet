package surface

import (
	"sort"
	"strconv"
	"unicode/utf8"
)

// PlanningJSON is a local JSON value used only by PlanningPrompt. It is not a
// wire type and has no provider or cache meaning.
type PlanningJSON struct {
	tag uint8
	b   bool
	n   int64
	s   string
	arr []PlanningJSON
	obj map[string]PlanningJSON
}

const (
	planningNull = iota
	planningBool
	planningInt
	planningString
	planningArray
	planningObject
)

func PlanningNull() PlanningJSON { return PlanningJSON{tag: planningNull} }

func PlanningBool(v bool) PlanningJSON { return PlanningJSON{tag: planningBool, b: v} }

func PlanningInt(v int64) PlanningJSON { return PlanningJSON{tag: planningInt, n: v} }

func PlanningString(v string) PlanningJSON { return PlanningJSON{tag: planningString, s: v} }

func PlanningArray(items ...PlanningJSON) PlanningJSON {
	return PlanningJSON{tag: planningArray, arr: append([]PlanningJSON(nil), items...)}
}

func PlanningObject(fields map[string]PlanningJSON) PlanningJSON {
	cp := make(map[string]PlanningJSON, len(fields))
	for k, v := range fields {
		cp[k] = v
	}
	return PlanningJSON{tag: planningObject, obj: cp}
}

// PlanningPrompt is an optional local helper that builds the gateway's existing
// two-string {system, user} input shape (coglet-llm request_body: exactly those
// two string keys). It is not a provider client, grant, authority, or cache-hit
// claim, and it adds no wire fields. Callers bound inputs and validate replies.
//
// System JSON uses fixed field order: identity, instructions, ordered kit,
// reply_schema. Kit order is preserved, never sorted. Nested object keys,
// including Unicode keys, are sorted by UTF-8 bytes. User JSON is observations,
// events, goals, program. Volatile tails must not change the system bytes.
type PlanningPrompt struct {
	Identity     string
	Instructions string
	Kit          []string
	ReplySchema  PlanningJSON
	Observations PlanningJSON
	Events       PlanningJSON
	Goals        PlanningJSON
	Program      PlanningJSON
}

// GatewayInput returns a two-entry map with keys "system" and "user" only.
func (p PlanningPrompt) GatewayInput() map[string]string {
	system, user := p.Build()
	return map[string]string{"system": system, "user": user}
}

// Build returns the exact system and user UTF-8 strings. No clock, random ID,
// or ambient state is consulted.
func (p PlanningPrompt) Build() (system, user string) {
	return string(encodeStable(p.Identity, p.Instructions, p.Kit, p.ReplySchema)),
		string(encodeTail(p.Observations, p.Events, p.Goals, p.Program))
}

func encodeStable(identity, instructions string, kit []string, schema PlanningJSON) []byte {
	dst := []byte(`{"identity":`)
	dst = appendJSONString(dst, identity)
	dst = append(dst, `,"instructions":`...)
	dst = appendJSONString(dst, instructions)
	dst = append(dst, `,"kit":[`...)
	for i, verb := range kit {
		if i > 0 {
			dst = append(dst, ',')
		}
		dst = appendJSONString(dst, verb)
	}
	dst = append(dst, `],"reply_schema":`...)
	dst = appendJSON(dst, schema)
	return append(dst, '}')
}

func encodeTail(observations, events, goals, program PlanningJSON) []byte {
	dst := []byte(`{"observations":`)
	dst = appendJSON(dst, observations)
	dst = append(dst, `,"events":`...)
	dst = appendJSON(dst, events)
	dst = append(dst, `,"goals":`...)
	dst = appendJSON(dst, goals)
	dst = append(dst, `,"program":`...)
	dst = appendJSON(dst, program)
	return append(dst, '}')
}

func appendJSON(dst []byte, v PlanningJSON) []byte {
	switch v.tag {
	case planningBool:
		if v.b {
			return append(dst, "true"...)
		}
		return append(dst, "false"...)
	case planningInt:
		return strconv.AppendInt(dst, v.n, 10)
	case planningString:
		return appendJSONString(dst, v.s)
	case planningArray:
		dst = append(dst, '[')
		for i, item := range v.arr {
			if i > 0 {
				dst = append(dst, ',')
			}
			dst = appendJSON(dst, item)
		}
		return append(dst, ']')
	case planningObject:
		keys := make([]string, 0, len(v.obj))
		for k := range v.obj {
			keys = append(keys, k)
		}
		sort.Strings(keys)
		dst = append(dst, '{')
		for i, k := range keys {
			if i > 0 {
				dst = append(dst, ',')
			}
			dst = appendJSONString(dst, k)
			dst = append(dst, ':')
			dst = appendJSON(dst, v.obj[k])
		}
		return append(dst, '}')
	default:
		return append(dst, "null"...)
	}
}

const hexDigits = "0123456789abcdef"

func appendJSONString(dst []byte, s string) []byte {
	dst = append(dst, '"')
	for i := 0; i < len(s); i++ {
		c := s[i]
		switch c {
		case '"', '\\':
			dst = append(dst, '\\', c)
		case '\b':
			dst = append(dst, '\\', 'b')
		case '\f':
			dst = append(dst, '\\', 'f')
		case '\n':
			dst = append(dst, '\\', 'n')
		case '\r':
			dst = append(dst, '\\', 'r')
		case '\t':
			dst = append(dst, '\\', 't')
		default:
			if c < 0x20 {
				dst = append(dst, '\\', 'u', '0', '0', hexDigits[c>>4], hexDigits[c&0x0f])
			} else if c < utf8.RuneSelf {
				dst = append(dst, c)
			} else {
				r, size := utf8.DecodeRuneInString(s[i:])
				dst = utf8.AppendRune(dst, r) // invalid bytes become U+FFFD
				i += size - 1
			}
		}
	}
	return append(dst, '"')
}

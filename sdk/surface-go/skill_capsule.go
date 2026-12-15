package surface

import (
	"bytes"
	"crypto/sha256"
	"encoding/json"
	"fmt"
	"io"
	"math"
	"regexp"
	"sort"
	"strconv"
	"strings"
	"unicode/utf16"
	"unicode/utf8"
)

const skillCapsuleMaxBytes = 65536

var capsuleName = regexp.MustCompile(`^[a-zA-Z][a-zA-Z0-9_]{0,63}$`)
var capsuleOp = regexp.MustCompile(`^[a-z][a-z0-9_]*\.[a-z][a-z0-9_]*$`)
var capsuleHash = regexp.MustCompile(`^sha256:[0-9a-f]{64}$`)

func capsuleError() error { return fmt.Errorf("skill capsule: invalid or oversized data") }

type capsuleObject = map[string]any

// SkillCapsule is an immutable, local offline trial compiled from the existing
// FactoryRuntime annotated trace shape. It is not a wire artifact, Factory
// Candidate, signed bundle, grant, or installable policy. A digest identifies
// content only; the caller owns recording authenticity and source-skill custody.
// No signature verification, live actions, model calls, IO or promotion occurs.
// The zero value refuses replay. Do not mutate input bytes concurrently.
type SkillCapsule struct {
	trace       capsuleObject
	regions     []any
	traceDigest string
}

// SkillCapsuleAction describes a deterministic operation; it is never dispatched.
type SkillCapsuleAction struct {
	Op   string
	Args any
}

// SkillCapsuleResidual is an explicit handoff to the source skill / residual
// instructions. It is data only, not permission or a request sent to a model.
type SkillCapsuleResidual struct {
	Op           string
	Instructions string
	SourceSkill  string
	Region       int
	Reason       string
	Params       map[string]any
	State        map[string]any
}

// SkillCapsuleResult contains independent JSON snapshots. A refused region
// preserves its entry state and emits no action; earlier successful regions stay
// in the offline result. StateHash hashes canonical JSON, not a runtime /data tree.
type SkillCapsuleResult struct {
	Status    string
	State     map[string]any
	StateHash string
	Actions   []SkillCapsuleAction
	Residual  *SkillCapsuleResidual
}

// CompileSkillCapsule consumes explicitly supplied recorded successful JSON:
// sourceSkill (sha256:<64 lowercase hex> content digest), parameters, bindings,
// steps [{region:{op,args,pre,post,writes},recorded:{args,before,after}}], residual
// {op:"llm.complete",instructions}. Expressions have exactly one of param, state,
// literal, record; guards are {path,equals}, writes {path,value}. See
// ExampleCompileSkillCapsule for executable usage. The shape is the existing
// Node FactoryRuntime trace, not a new public wire/ABI contract. No ticket,
// Candidate admission, signature or adapter grant decision is accepted here.
//
// Bounds: 64 KiB per input/expanded JSON value, 2..64 regions, 1..32 parameters,
// 1..32 pre/post guards and writes, 1..16 path components, expression depth 16,
// JSON depth 128, and 4000 UTF-16 units of residual instructions. Unknown fields,
// duplicate keys, invalid Unicode, incomplete/discontinuous or ungrounded traces
// refuse compilation. All parameter slots must be referenced. Archive templates
// must reproduce actual arguments and snapshots; this does not prove authenticity.
func CompileSkillCapsule(recorded []byte) (*SkillCapsule, error) {
	v, err := capsuleDecode(recorded)
	if err != nil {
		return nil, err
	}
	t, ok := v.(map[string]any)
	if !ok || !capsuleKeys(t, "sourceSkill", "parameters", "bindings", "steps", "residual") {
		return nil, capsuleError()
	}
	source, _ := t["sourceSkill"].(string)
	if !capsuleHash.MatchString(source) {
		return nil, capsuleError()
	}
	schema, ok := t["parameters"].(map[string]any)
	if !ok {
		return nil, capsuleError()
	}
	bindings, ok := t["bindings"].(map[string]any)
	if !ok || !capsuleParameters(schema, bindings) {
		return nil, capsuleError()
	}
	steps, ok := t["steps"].([]any)
	if !ok || len(steps) < 2 || len(steps) > 64 {
		return nil, capsuleError()
	}
	residual, ok := t["residual"].(map[string]any)
	if !ok || !capsuleKeys(residual, "op", "instructions") || residual["op"] != "llm.complete" {
		return nil, capsuleError()
	}
	instructions, ok := residual["instructions"].(string)
	if !ok || strings.TrimSpace(instructions) == "" || len(utf16.Encode([]rune(instructions))) > 4000 {
		return nil, capsuleError()
	}
	c := &SkillCapsule{trace: t, traceDigest: capsuleDigest(t)}
	used := map[string]bool{}
	var previous any
	for i, raw := range steps {
		step, ok := raw.(map[string]any)
		if !ok || !capsuleKeys(step, "region", "recorded") {
			return nil, capsuleError()
		}
		r, ok := step["region"].(map[string]any)
		if !ok || !capsuleRegion(r, schema, used) {
			return nil, capsuleError()
		}
		observed, ok := step["recorded"].(map[string]any)
		if !ok || !capsuleKeys(observed, "args", "before", "after") {
			return nil, capsuleError()
		}
		before, ok := observed["before"].(map[string]any)
		if !ok {
			return nil, capsuleError()
		}
		if i > 0 && !capsuleEqual(previous, before) {
			return nil, capsuleError()
		}
		next, args, reason := capsuleAdvance(r, bindings, before)
		if reason != "" || !capsuleEqual(args, observed["args"]) || !capsuleEqual(next, observed["after"]) {
			return nil, capsuleError()
		}
		previous = observed["after"]
		c.regions = append(c.regions, r)
	}
	if len(used) != len(schema) {
		return nil, capsuleError()
	}
	return c, nil
}

// TraceDigest returns the content identity of the supplied trace, not authority.
func (c *SkillCapsule) TraceDigest() string {
	if c == nil {
		return ""
	}
	return c.traceDigest
}

// Replay applies pure, bounded transitions to a private copy of initialState.
// Params and state are JSON objects encoded as bytes, with exact parameter keys
// and types. No callbacks or effects exist. On failed pre/post guards or expanded
// value overflow, the result contains residual handoff data and the last committed
// offline snapshot. Invalid inputs instead return an error and no result.
func (c *SkillCapsule) Replay(params, initialState []byte) (*SkillCapsuleResult, error) {
	if c == nil || c.trace == nil {
		return nil, capsuleError()
	}
	p, e := capsuleDecode(params)
	if e != nil {
		return nil, e
	}
	bindings, ok := p.(map[string]any)
	if !ok || !capsuleParameters(c.trace["parameters"].(map[string]any), bindings) {
		return nil, capsuleError()
	}
	s, e := capsuleDecode(initialState)
	if e != nil {
		return nil, e
	}
	state, ok := s.(map[string]any)
	if !ok {
		return nil, capsuleError()
	}
	result := &SkillCapsuleResult{Status: "completed", Actions: []SkillCapsuleAction{}}
	for i, raw := range c.regions {
		next, args, reason := capsuleAdvance(raw.(map[string]any), bindings, state)
		if reason != "" {
			result.Status = "residual"
			result.Residual = &SkillCapsuleResidual{Op: "llm.complete", Instructions: c.trace["residual"].(map[string]any)["instructions"].(string), SourceSkill: c.trace["sourceSkill"].(string), Region: i, Reason: reason, Params: capsuleClone(bindings).(map[string]any), State: capsuleClone(state).(map[string]any)}
			break
		}
		state = next
		result.Actions = append(result.Actions, SkillCapsuleAction{Op: raw.(map[string]any)["op"].(string), Args: args})
	}
	result.State = state
	result.StateHash = capsuleDigest(state)
	return result, nil
}

func capsuleKeys(o map[string]any, keys ...string) bool {
	if len(o) != len(keys) {
		return false
	}
	for _, k := range keys {
		if _, ok := o[k]; !ok {
			return false
		}
	}
	return true
}
func capsuleValidName(s string) bool {
	return capsuleName.MatchString(s) && s != "constructor" && s != "prototype" && s != "__proto__"
}
func capsulePath(v any) ([]string, bool) {
	a, ok := v.([]any)
	if !ok || len(a) == 0 || len(a) > 16 {
		return nil, false
	}
	p := make([]string, len(a))
	for i, x := range a {
		s, ok := x.(string)
		if !ok || !capsuleValidName(s) {
			return nil, false
		}
		p[i] = s
	}
	return p, true
}
func capsuleParameters(schema, params map[string]any) bool {
	if len(schema) == 0 || len(schema) > 32 || len(schema) != len(params) {
		return false
	}
	for k, t := range schema {
		v, exists := params[k]
		if !exists || !capsuleValidName(k) {
			return false
		}
		switch t {
		case "string":
			if _, ok := v.(string); !ok {
				return false
			}
		case "boolean":
			if _, ok := v.(bool); !ok {
				return false
			}
		case "integer":
			n, ok := v.(float64)
			if !ok || math.Trunc(n) != n || math.Abs(n) > 9007199254740991 {
				return false
			}
		default:
			return false
		}
	}
	return true
}
func capsuleExpression(v any, schema map[string]any, used map[string]bool, depth int) bool {
	e, ok := v.(map[string]any)
	if !ok || len(e) != 1 || depth > 16 {
		return false
	}
	for k, v := range e {
		switch k {
		case "param":
			s, ok := v.(string)
			if !ok || !capsuleValidName(s) {
				return false
			}
			if _, ok := schema[s]; !ok {
				return false
			}
			used[s] = true
		case "state":
			_, ok := capsulePath(v)
			return ok
		case "literal":
			return true
		case "record":
			record, ok := v.(map[string]any)
			if !ok {
				return false
			}
			for k, x := range record {
				if !capsuleValidName(k) || !capsuleExpression(x, schema, used, depth+1) {
					return false
				}
			}
		default:
			return false
		}
	}
	return true
}
func capsuleRegion(r, schema map[string]any, used map[string]bool) bool {
	if !capsuleKeys(r, "op", "args", "pre", "post", "writes") {
		return false
	}
	op, ok := r["op"].(string)
	if !ok || !capsuleOp.MatchString(op) || strings.HasPrefix(op, "llm.") || strings.HasPrefix(op, "manage.") || strings.HasPrefix(op, "factory.") {
		return false
	}
	if !capsuleExpression(r["args"], schema, used, 0) {
		return false
	}
	for _, key := range []string{"pre", "post", "writes"} {
		list, ok := r[key].([]any)
		if !ok || len(list) == 0 || len(list) > 32 {
			return false
		}
		field := "equals"
		if key == "writes" {
			field = "value"
		}
		for _, raw := range list {
			g, ok := raw.(map[string]any)
			if !ok || !capsuleKeys(g, "path", field) {
				return false
			}
			if _, ok := capsulePath(g["path"]); !ok || !capsuleExpression(g[field], schema, used, 0) {
				return false
			}
		}
	}
	return true
}
func capsuleRead(state any, path []string) (any, bool) {
	for _, k := range path {
		m, ok := state.(map[string]any)
		if !ok {
			return nil, false
		}
		state, ok = m[k]
		if !ok {
			return nil, false
		}
	}
	return state, true
}
func capsuleEval(raw any, params, state map[string]any) (any, bool) {
	e := raw.(map[string]any)
	var v any
	if p, ok := e["param"]; ok {
		v = params[p.(string)]
	} else if p, ok := e["state"]; ok {
		path, _ := capsulePath(p)
		var found bool
		v, found = capsuleRead(state, path)
		if !found {
			return nil, false
		}
	} else if x, ok := e["literal"]; ok {
		v = x
	} else {
		record := map[string]any{}
		for k, x := range e["record"].(map[string]any) {
			value, ok := capsuleEval(x, params, state)
			if !ok {
				return nil, false
			}
			record[k] = value
		}
		v = record
	}
	if len(capsuleCanonical(v)) > skillCapsuleMaxBytes {
		return nil, false
	}
	return capsuleClone(v), true
}
func capsuleMatches(raw any, params, state map[string]any) bool {
	for _, x := range raw.([]any) {
		g := x.(map[string]any)
		p, _ := capsulePath(g["path"])
		a, ok := capsuleRead(state, p)
		if !ok {
			return false
		}
		b, ok := capsuleEval(g["equals"], params, state)
		if !ok || !capsuleEqual(a, b) {
			return false
		}
	}
	return true
}
func capsuleAdvance(r, params, state map[string]any) (map[string]any, any, string) {
	if !capsuleMatches(r["pre"], params, state) {
		return nil, nil, "precondition"
	}
	next := capsuleClone(state).(map[string]any)
	for _, x := range r["writes"].([]any) {
		w := x.(map[string]any)
		p, _ := capsulePath(w["path"])
		parent, ok := capsuleRead(next, p[:len(p)-1])
		if !ok {
			return nil, nil, "state binding"
		}
		m, ok := parent.(map[string]any)
		if !ok {
			return nil, nil, "state binding"
		}
		v, ok := capsuleEval(w["value"], params, state)
		if !ok {
			return nil, nil, "state binding"
		}
		m[p[len(p)-1]] = v
	}
	if len(capsuleCanonical(next)) > skillCapsuleMaxBytes {
		return nil, nil, "state binding"
	}
	if !capsuleMatches(r["post"], params, next) {
		return nil, nil, "postcondition"
	}
	args, ok := capsuleEval(r["args"], params, state)
	if !ok {
		return nil, nil, "state binding"
	}
	return next, args, ""
}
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
func capsuleString(s string) string {
	// JSON.stringify leaves Unicode separators intact. Encode by rune rather
	// than replacing escape substrings, which would corrupt literal \\u2028.
	var b strings.Builder
	b.WriteByte('"')
	for _, r := range s {
		switch r {
		case '"', '\\':
			b.WriteByte('\\')
			b.WriteRune(r)
		case '\b':
			b.WriteString(`\b`)
		case '\f':
			b.WriteString(`\f`)
		case '\n':
			b.WriteString(`\n`)
		case '\r':
			b.WriteString(`\r`)
		case 9:
			b.WriteByte(92)
			b.WriteByte('t')
		default:
			if r < 0x20 {
				fmt.Fprintf(&b, `\u%04x`, r)
			} else {
				b.WriteRune(r)
			}
		}
	}
	b.WriteByte('"')
	return b.String()
}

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

package surface

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"sort"
	"strconv"
	"strings"
	"unicode/utf8"
)

// Fixed ceilings apply to every evaluation, including trusted kernel results.
const (
	WatchExprMaxInputBytes  = 1 << 20 // combined expression and snapshot bytes
	WatchExprMaxDepth       = 64      // root expression/value has depth zero
	WatchExprMaxNodes       = 16384   // combined decoded input JSON nodes
	WatchExprMaxOutputBytes = 65536   // each materialized value, JSON encoded
	WatchExprMaxOperations  = 1000000
	watchJSONDepth          = 192 // AST wrappers plus nested literal values
)

var (
	ErrWatchExprInvalid   = errors.New("watch expression: invalid")
	ErrWatchExprExhausted = errors.New("watch expression: exhausted")
)

// WatchExprMissingKernel identifies a Call not present in the supplied registry.
type WatchExprMissingKernel string

func (e WatchExprMissingKernel) Error() string {
	return "watch expression: missing kernel: " + string(e)
}

// WatchExprBudget is local to one evaluation. Kernels must charge BEFORE work.
// It is not safe for concurrent use; kernels must not retain it.
type WatchExprBudget struct{ limit, used uint64 }

func (b *WatchExprBudget) Charge(n uint64) error {
	if n > b.limit-b.used {
		return ErrWatchExprExhausted
	}
	b.used += n
	return nil
}
func (b *WatchExprBudget) Used() uint64      { return b.used }
func (b *WatchExprBudget) Remaining() uint64 { return b.limit - b.used }

// WatchExprKernel is explicitly trusted caller code: deterministic, read-only,
// bounded and synchronous. Arguments are detached JSON copies. Return a JSON
// value, not an expression. Charge through budget before doing work. The evaluator
// cannot enforce purity or preempt arbitrary Go callbacks. No host is attached.
type WatchExprKernel func(args []json.RawMessage, budget *WatchExprBudget) (json.RawMessage, error)

// EvaluateWatchExpr evaluates the existing Rust watches::Expr JSON AST against
// caller-supplied snapshots. A nil previous snapshot means no history; JSON null
// is a supplied snapshot. Kernels are never discovered implicitly. operations
// must be <= WatchExprMaxOperations (zero permits no work). Returned JSON owns its
// bytes; inputs and registry are never mutated, on success or failure. No partial
// result is returned on error. Callers must not concurrently mutate the inputs.
//
// Numbers copied into results must be signed-64 or unsigned-64 JSON integers;
// Lt and MinBy keys require signed-64 integers. Predicates require actual JSON
// booleans, not Go/JavaScript/Python truthiness. All/Any/Some short-circuit;
// MinBy preserves the first tie and returns null for an empty list.
func EvaluateWatchExpr(expr, current, previous []byte, kernels map[string]WatchExprKernel, operations uint64) ([]byte, error) {
	if operations > WatchExprMaxOperations || len(expr) > WatchExprMaxInputBytes || len(current) > WatchExprMaxInputBytes-len(expr) || len(previous) > WatchExprMaxInputBytes-len(expr)-len(current) {
		return nil, ErrWatchExprExhausted
	}
	nodes := 0
	source, err := watchDecode(expr, &nodes)
	if err != nil {
		return nil, err
	}
	ast, err := watchParse(source, 0)
	if err != nil {
		return nil, err
	}
	obs, err := watchDecode(current, &nodes)
	if err != nil {
		return nil, err
	}
	var old any
	if previous != nil {
		old, err = watchDecode(previous, &nodes)
		if err != nil {
			return nil, err
		}
	}
	b := &WatchExprBudget{limit: operations}
	v, err := ast.eval(obs, old, previous != nil, nil, kernels, b, 0)
	if err != nil {
		return nil, err
	}
	out, err := json.Marshal(v)
	if err != nil {
		return nil, ErrWatchExprInvalid
	}
	if len(out) > WatchExprMaxOutputBytes {
		return nil, ErrWatchExprExhausted
	}
	return out, nil
}

// Token decoding bounds allocation before constructing containers and rejects
// duplicate fields (including duplicate op), trailing values and invalid UTF-8.
func watchDecode(raw []byte, nodes *int) (any, error) {
	if !utf8.Valid(raw) || !watchUnicodeEscapes(raw) {
		return nil, ErrWatchExprInvalid
	}
	d := json.NewDecoder(bytes.NewReader(raw))
	d.UseNumber()
	var read func(int) (any, error)
	read = func(depth int) (any, error) {
		if depth > watchJSONDepth || *nodes >= WatchExprMaxNodes {
			return nil, ErrWatchExprExhausted
		}
		*nodes++
		t, err := d.Token()
		if err != nil {
			return nil, ErrWatchExprInvalid
		}
		switch t {
		case json.Delim('{'):
			m := map[string]any{}
			for d.More() {
				k, err := d.Token()
				if err != nil {
					return nil, ErrWatchExprInvalid
				}
				key, ok := k.(string)
				if !ok {
					return nil, ErrWatchExprInvalid
				}
				if _, exists := m[key]; exists {
					return nil, ErrWatchExprInvalid
				}
				v, err := read(depth + 1)
				if err != nil {
					return nil, err
				}
				m[key] = v
			}
			if end, err := d.Token(); err != nil || end != json.Delim('}') {
				return nil, ErrWatchExprInvalid
			}
			return m, nil
		case json.Delim('['):
			a := []any{}
			for d.More() {
				v, err := read(depth + 1)
				if err != nil {
					return nil, err
				}
				a = append(a, v)
			}
			if end, err := d.Token(); err != nil || end != json.Delim(']') {
				return nil, ErrWatchExprInvalid
			}
			return a, nil
		default:
			switch t.(type) {
			case nil, bool, string, json.Number:
				return t, nil
			}
			return nil, ErrWatchExprInvalid
		}
	}
	v, err := read(0)
	if err != nil {
		return nil, err
	}
	if _, err = d.Token(); err != io.EOF {
		return nil, ErrWatchExprInvalid
	}
	return v, nil
}

// encoding/json replaces lone UTF-16 surrogates; serde_json refuses them.
// Validate escapes before token decoding can lose that distinction. Other JSON
// syntax is still checked by the decoder. Escaped backslashes are skipped.
func watchUnicodeEscapes(raw []byte) bool {
	unit := func(at int) (uint64, bool) {
		if at+6 > len(raw) || raw[at] != '\\' || raw[at+1] != 'u' {
			return 0, false
		}
		n, err := strconv.ParseUint(string(raw[at+2:at+6]), 16, 16)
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
		if !ok {
			return false
		}
		if n >= 0xD800 && n <= 0xDBFF {
			low, ok := unit(i + 6)
			if !ok || low < 0xDC00 || low > 0xDFFF {
				return false
			}
			i += 6
		} else if n >= 0xDC00 && n <= 0xDFFF {
			return false
		}
		i += 5
	}
	return true
}

type watchAST struct {
	op, text string
	value    any
	children []*watchAST
}

func watchParse(v any, depth int) (*watchAST, error) {
	if depth > WatchExprMaxDepth {
		return nil, ErrWatchExprInvalid
	}
	m, ok := v.(map[string]any)
	if !ok {
		return nil, ErrWatchExprInvalid
	}
	op, ok := m["op"].(string)
	if !ok {
		return nil, ErrWatchExprInvalid
	}
	e := &watchAST{op: op}
	fields := []string{}
	many := false
	switch op {
	case "Literal":
		fields = []string{"value"}
		e.value = m["value"]
	case "Read", "Item":
		fields = []string{"pointer"}
		e.text, ok = m["pointer"].(string)
	case "Not", "Changed":
		fields = []string{"expr"}
	case "Count":
		fields = []string{"list"}
	case "Eq", "Lt":
		fields = []string{"left", "right"}
	case "Some", "Filter":
		fields = []string{"list", "predicate"}
	case "MinBy":
		fields = []string{"list", "key"}
	case "All", "Any":
		fields = []string{"exprs"}
		many = true
	case "Call":
		fields = []string{"name", "args"}
		many = true
		e.text, ok = m["name"].(string)
	default:
		return nil, ErrWatchExprInvalid
	}
	if !ok || len(m) != len(fields)+1 {
		return nil, ErrWatchExprInvalid
	}
	for _, f := range fields {
		if _, exists := m[f]; !exists {
			return nil, ErrWatchExprInvalid
		}
	}
	if op == "Literal" || op == "Read" || op == "Item" {
		return e, nil
	}
	var values []any
	if many {
		values, ok = m[fields[len(fields)-1]].([]any)
		if !ok {
			return nil, ErrWatchExprInvalid
		}
	} else {
		for _, f := range fields {
			values = append(values, m[f])
		}
	}
	for _, v := range values {
		c, err := watchParse(v, depth+1)
		if err != nil {
			return nil, err
		}
		e.children = append(e.children, c)
	}
	return e, nil
}

func watchInteger(n json.Number) (json.Number, error) {
	// serde_json represents negative zero as a floating-point number.
	if n == "-0" {
		return "", ErrWatchExprInvalid
	}
	if i, err := strconv.ParseInt(string(n), 10, 64); err == nil {
		return json.Number(strconv.FormatInt(i, 10)), nil
	}
	if u, err := strconv.ParseUint(string(n), 10, 64); err == nil {
		return json.Number(strconv.FormatUint(u, 10)), nil
	}
	return "", ErrWatchExprInvalid
}

// Each copy meters nodes and UTF-8 payload bytes like Rust, and caps encoded
// bytes before growing the result. Sorted object traversal makes budgets stable.
func watchCopy(v any, b *WatchExprBudget) (any, error) {
	size := 0
	add := func(n int) error {
		if n > WatchExprMaxOutputBytes-size {
			return ErrWatchExprExhausted
		}
		size += n
		return nil
	}
	var cp func(any, int) (any, error)
	cp = func(v any, depth int) (any, error) {
		if depth > WatchExprMaxDepth {
			return nil, ErrWatchExprInvalid
		}
		if err := b.Charge(1); err != nil {
			return nil, err
		}
		switch x := v.(type) {
		case []any:
			if err := add(2); err != nil {
				return nil, err
			}
			out := []any{}
			for i, v := range x {
				if i > 0 {
					if err := add(1); err != nil {
						return nil, err
					}
				}
				c, err := cp(v, depth+1)
				if err != nil {
					return nil, err
				}
				out = append(out, c)
			}
			return out, nil
		case map[string]any:
			if err := add(2); err != nil {
				return nil, err
			}
			out := map[string]any{}
			keys := make([]string, 0, len(x))
			for k := range x {
				keys = append(keys, k)
			}
			sort.Strings(keys)
			for i, k := range keys {
				if err := b.Charge(uint64(len(k))); err != nil {
					return nil, err
				}
				encoded, _ := json.Marshal(k)
				n := len(encoded) + 1
				if i > 0 {
					n++
				}
				if err := add(n); err != nil {
					return nil, err
				}
				c, err := cp(x[k], depth+1)
				if err != nil {
					return nil, err
				}
				out[k] = c
			}
			return out, nil
		case string:
			if err := b.Charge(uint64(len(x))); err != nil {
				return nil, err
			}
		case json.Number:
			n, err := watchInteger(x)
			if err != nil {
				return nil, err
			}
			v = n
		}
		raw, err := json.Marshal(v)
		if err != nil {
			return nil, ErrWatchExprInvalid
		}
		if err := add(len(raw)); err != nil {
			return nil, err
		}
		return v, nil
	}
	return cp(v, 0)
}

func watchPointer(v any, pointer string) (any, error) {
	if pointer == "" {
		return v, nil
	}
	if !strings.HasPrefix(pointer, "/") {
		return nil, ErrWatchExprInvalid
	}
	for _, part := range strings.Split(pointer[1:], "/") {
		// serde_json pointer unescapes ~1 and then ~0 (other ~ sequences stay literal).
		part = strings.ReplaceAll(strings.ReplaceAll(part, "~1", "/"), "~0", "~")
		switch x := v.(type) {
		case map[string]any:
			var ok bool
			v, ok = x[part]
			if !ok {
				return nil, ErrWatchExprInvalid
			}
		case []any:
			if part == "" || (len(part) > 1 && part[0] == '0') {
				return nil, ErrWatchExprInvalid
			}
			for _, c := range part {
				if c < '0' || c > '9' {
					return nil, ErrWatchExprInvalid
				}
			}
			i, err := strconv.ParseUint(part, 10, 64)
			if err != nil || i >= uint64(len(x)) {
				return nil, ErrWatchExprInvalid
			}
			v = x[i]
		default:
			return nil, ErrWatchExprInvalid
		}
	}
	return v, nil
}
func watchBool(v any) (bool, error) {
	x, ok := v.(bool)
	if !ok {
		return false, ErrWatchExprInvalid
	}
	return x, nil
}
func watchSigned(v any) (int64, error) {
	n, ok := v.(json.Number)
	if !ok {
		return 0, ErrWatchExprInvalid
	}
	i, err := n.Int64()
	if err != nil {
		return 0, ErrWatchExprInvalid
	}
	return i, nil
}
func watchEqual(a, b any) bool {
	x, _ := json.Marshal(a)
	y, _ := json.Marshal(b)
	return bytes.Equal(x, y)
}

func (e *watchAST) eval(obs, prev any, hasPrev bool, item any, kernels map[string]WatchExprKernel, b *WatchExprBudget, depth int) (any, error) {
	if depth > WatchExprMaxDepth {
		return nil, ErrWatchExprInvalid
	}
	if err := b.Charge(1); err != nil {
		return nil, err
	}
	child := func(i int) (any, error) { return e.children[i].eval(obs, prev, hasPrev, item, kernels, b, depth+1) }
	switch e.op {
	case "Literal":
		return watchCopy(e.value, b)
	case "Read", "Item":
		if err := b.Charge(uint64(len(e.text))); err != nil {
			return nil, err
		}
		root := obs
		if e.op == "Item" {
			root = item
		}
		v, err := watchPointer(root, e.text)
		if err != nil {
			return nil, err
		}
		return watchCopy(v, b)
	case "Not":
		v, err := child(0)
		if err != nil {
			return nil, err
		}
		yes, err := watchBool(v)
		return !yes, err
	case "All", "Any":
		all := e.op == "All"
		for i := range e.children {
			v, err := child(i)
			if err != nil {
				return nil, err
			}
			yes, err := watchBool(v)
			if err != nil {
				return nil, err
			}
			if yes != all {
				return yes, nil
			}
		}
		return all, nil
	case "Eq", "Lt":
		a, err := child(0)
		if err != nil {
			return nil, err
		}
		var x int64
		if e.op == "Lt" {
			x, err = watchSigned(a)
			if err != nil {
				return nil, err
			}
		}
		c, err := child(1)
		if err != nil {
			return nil, err
		}
		if e.op == "Eq" {
			return watchEqual(a, c), nil
		}
		y, err := watchSigned(c)
		if err != nil {
			return nil, err
		}
		return x < y, nil
	case "Changed":
		if !hasPrev {
			return false, nil
		}
		a, err := child(0)
		if err != nil {
			return nil, err
		}
		c, err := e.children[0].eval(prev, nil, false, item, kernels, b, depth+1)
		if err != nil {
			return nil, err
		}
		return !watchEqual(a, c), nil
	case "Call":
		if err := b.Charge(uint64(len(e.text))); err != nil {
			return nil, err
		}
		args := make([]json.RawMessage, 0, len(e.children))
		for i := range e.children {
			v, err := child(i)
			if err != nil {
				return nil, err
			}
			raw, _ := json.Marshal(v)
			args = append(args, raw)
		}
		k := kernels[e.text]
		if k == nil {
			return nil, WatchExprMissingKernel(e.text)
		}
		raw, err := k(args, b)
		if err != nil {
			return nil, err
		}
		if len(raw) > WatchExprMaxOutputBytes {
			return nil, ErrWatchExprExhausted
		}
		nodes := 0
		v, err := watchDecode(raw, &nodes)
		if err != nil {
			return nil, err
		}
		return watchCopy(v, b)
	case "Count", "Some", "Filter", "MinBy":
		v, err := child(0)
		if err != nil {
			return nil, err
		}
		if e.op == "Filter" {
			if err := b.Charge(1); err != nil {
				return nil, err
			}
		}
		list, ok := v.([]any)
		if !ok {
			return nil, ErrWatchExprInvalid
		}
		if e.op == "Count" {
			return json.Number(strconv.Itoa(len(list))), nil
		}
		out := []any{}
		var best any
		var key int64
		found := false
		// Track Filter's total serialized output before append; individual copies
		// also enforce the same ceiling and carry the Rust copy charge.
		outputSize := 2
		for _, candidate := range list {
			p, err := e.children[1].eval(obs, prev, hasPrev, candidate, kernels, b, depth+1)
			if err != nil {
				return nil, err
			}
			if e.op == "MinBy" {
				n, err := watchSigned(p)
				if err != nil {
					return nil, err
				}
				if !found || n < key {
					key = n
					best = candidate
					found = true
				}
				continue
			}
			yes, err := watchBool(p)
			if err != nil {
				return nil, err
			}
			if !yes {
				continue
			}
			if e.op == "Some" {
				return true, nil
			}
			c, err := watchCopy(candidate, b)
			if err != nil {
				return nil, err
			}
			raw, _ := json.Marshal(c)
			n := len(raw)
			if len(out) > 0 {
				n++
			}
			if n > WatchExprMaxOutputBytes-outputSize {
				return nil, ErrWatchExprExhausted
			}
			outputSize += n
			out = append(out, c)
		}
		if e.op == "Some" {
			return false, nil
		}
		if e.op == "MinBy" {
			return watchCopy(best, b)
		}
		return out, nil
	}
	return nil, fmt.Errorf("%w: op", ErrWatchExprInvalid)
}

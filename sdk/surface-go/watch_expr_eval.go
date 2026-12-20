package surface

import (
	"bytes"
	"encoding/json"
	"fmt"
	"strconv"
	"strings"
)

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

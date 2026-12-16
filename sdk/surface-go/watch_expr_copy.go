package surface

import (
	"encoding/json"
	"sort"
	"strconv"
)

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

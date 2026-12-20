package surface

import (
	"bytes"
	"encoding/json"
	"io"
)

// Token decoding bounds allocation before constructing containers and rejects
// duplicate fields (including duplicate op), trailing values and invalid UTF-8.
func watchDecode(raw []byte, nodes *int) (any, error) {
	if !recordedJSONStringsValid(raw) {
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

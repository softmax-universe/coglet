package surface

import (
	"math"
	"regexp"
	"strings"
)

var capsuleName = regexp.MustCompile(`^[a-zA-Z][a-zA-Z0-9_]{0,63}$`)
var capsuleOp = regexp.MustCompile(`^[a-z][a-z0-9_]*\.[a-z][a-z0-9_]*$`)
var capsuleHash = regexp.MustCompile(`^sha256:[0-9a-f]{64}$`)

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

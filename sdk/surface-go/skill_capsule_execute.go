package surface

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

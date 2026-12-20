package surface

import (
	"fmt"
	"strings"
	"unicode/utf16"
)

const skillCapsuleMaxBytes = 65536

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

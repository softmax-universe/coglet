package surface

import (
	"encoding/json"
	"errors"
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

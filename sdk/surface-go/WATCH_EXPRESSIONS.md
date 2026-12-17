# Read-only watch expressions

`EvaluateWatchExpr` is an opt-in, caller-owned evaluator for the JSON AST in
`sdk/fast-loop/src/watches.rs`. It does not install watches or laws, execute verbs,
attach to a host, fetch snapshots, or call a model. The shared corpus is consumed
unchanged from `../fast-loop/tests/fixtures/exprs.json`.

```go
result, err := surface.EvaluateWatchExpr(
    []byte(`{"op":"Lt","left":{"op":"Read","pointer":"/me/hunger"},"right":{"op":"Literal","value":3}}`),
    []byte(`{"me":{"hunger":2}}`),
    nil, // no previous snapshot
    nil, // no kernels
    1000,
)
// result is JSON true; err is nil.
```

Run the executable example and shared acceptance tests:

```sh
go test ./... -run 'ExampleEvaluateWatchExpr|TestWatchExpr' -count=1
```

## AST and values

Objects have exactly the fields listed below, plus `op`. There is no source-code
parser or additional grammar. JSON pointers are relative to the supplied snapshot
or current list candidate; an empty pointer selects the root. Missing paths fail.

| op | fields | result |
| --- | --- | --- |
| Literal | value | detached integer-only JSON value |
| Read | pointer | snapshot value |
| Item | pointer | current candidate (null outside a list predicate) |
| Not | expr | boolean negation |
| All, Any | exprs | short-circuit booleans; empty All=true, Any=false |
| Eq | left, right | structural equality (boolean true is not integer 1) |
| Lt | left, right | signed 64-bit integer comparison |
| Count | list | array length |
| Some | list, predicate | short-circuit boolean |
| Filter | list, predicate | stable-order subset |
| MinBy | list, key | first minimum signed integer key; empty list yields null |
| Changed | expr | unequal current/previous values; false without previous |
| Call | name, args | explicitly supplied trusted kernel result |

Logic and predicates accept only JSON booleans, never truthy integers, strings,
nulls, arrays or objects. Copied numbers must fit signed or unsigned 64-bit JSON
integers, not fractions or exponent notation. JSON decoding preserves large
integers rather than rounding through float64. A nil previous byte slice means no
history; the bytes `null` mean an explicitly supplied previous null snapshot.
Changed preserves the current Item binding while evaluating the old snapshot,
matching Rust. Invalid unselected branches are still structurally validated, but
short-circuit branches are not evaluated.

## Resource and ownership contract

Fixed ceilings cannot be raised by callers:

- Combined expression/current/previous input: 1 MiB (including whitespace).
- Combined decoded input: 16,384 JSON value nodes (object keys are payload bytes,
  not nodes); JSON nesting: 192, allowing AST wrappers and literal containers.
- AST and copied-value depth: 64, with the root at depth zero.
- Each materialized value: 65,536 JSON-encoded bytes, including quotes/escapes.
- Evaluation operations: caller-selected 0 through 1,000,000 inclusive.

Evaluation charges one per visited AST node and copied JSON node, plus UTF-8 bytes
of copied strings/object keys, pointers and kernel names. Filter charges its
output container and selected copies. Kernel work must be separately charged
before execution. Input decoding and AST validation have independent fixed byte,
node and depth bounds; they do not consume the evaluation operation allowance.
Go's JSON escaping determines the byte-size ceiling, not Rust serialization size.

`ErrWatchExprInvalid` denotes malformed AST/JSON, missing pointers, invalid value
types or expression/value depth. `ErrWatchExprExhausted` denotes input/node/JSON
nesting/output/operation ceilings. Missing calls return a typed
`WatchExprMissingKernel` containing the name; use `errors.As` to inspect it.
Kernel errors propagate unchanged. Every error returns nil output.

Input bytes, registry and snapshots are never mutated; returned output and kernel
arguments are detached copies. Do not mutate caller inputs concurrently. There
is no evaluator state to commit or roll back. Duplicate JSON fields and invalid
UTF-8 are refused. The API has no runtime, filesystem, grant or network access.

## Trusted kernels

Pass only deterministic, bounded, read-only callbacks you explicitly trust:

```go
kernels := map[string]surface.WatchExprKernel{
    "identity": func(args []json.RawMessage, b *surface.WatchExprBudget) (json.RawMessage, error) {
        if err := b.Charge(1); err != nil { return nil, err }
        if len(args) != 1 { return nil, surface.ErrWatchExprInvalid }
        return args[0], nil
    },
}
```

A callback receives only detached argument JSON and the local operation budget.
Its result is decoded, bounded and copied before returning to the expression.
Arbitrary Go callbacks cannot be preempted or made pure by this API: callers own
that trust boundary. Kernels must not retain the budget or mutate shared state,
including on failure. No ambient registry or host function fallback exists.

# Guest read-only watch expressions

`watch_expr::evaluate` is opt-in pure SDK code: it reads only caller-supplied JSON
snapshots. It never installs watches or laws, dispatches actions, attaches a Host,
reads a clock, performs I/O, or discovers kernels. It uses the unchanged AST from
`../fast-loop/src/watches.rs` and corpus from
`../fast-loop/tests/fixtures/exprs.json`.

```rust
use coglet_guest_rust::watch_expr::evaluate;
let result = evaluate(
    br#"{"op":"Lt","left":{"op":"Read","pointer":"/hunger"},"right":{"op":"Literal","value":3}}"#,
    br#"{"hunger":2}"#,
    None,
    &(), // no kernels
    1000,
).unwrap();
assert_eq!(result, serde_json::json!(true));
```

The AST/value semantics and fixed ceilings follow
[the shared contract](../surface-go/WATCH_EXPRESSIONS.md): combined input 1 MiB,
16,384 decoded nodes, JSON depth 192, AST/copied-value depth 64, each materialized
value 65,536 JSON-encoded bytes, and caller-selected 0..=1,000,000 operations.
Rust serde_json escaping determines encoded sizes, not Go's HTML escaping.
Decoding and structural validation are bounded independently of evaluation fuel.
Unselected branches are structurally validated but not evaluated. Copied numbers
must be signed/unsigned 64-bit integers; fractions/exponents and negative zero
are invalid, and signed comparisons require signed 64-bit integers. No number is
rounded through floating point. Duplicate fields and invalid UTF-8 are refused.

`None` previous input means no history; `Some(b"null")` is a previous snapshot.
Changed evaluates the old snapshot with the current Item binding. Returned Values
and kernel arguments are detached; caller bytes are unchanged even on failure.
Errors are `EvalError::{Invalid, Exhausted, MissingKernel(String)}`; no partial
output is returned. Kernel errors propagate.

Implement `Kernels` only with explicitly trusted deterministic, bounded,
read-only callbacks, charging `Budget::charge` before work. Callbacks receive only
detached arguments and the local budget; returned Values are bounded and copied.
The evaluator cannot preempt arbitrary Rust callbacks or enforce their purity.
Kernels must not retain the budget or mutate shared state, including on error.

Verification:

```sh
cargo test --locked -p coglet-guest-rust --test watch_expr
cargo build --locked -p coglet-guest-rust --target wasm32-wasip1
python3 scripts/check_structure.py
```

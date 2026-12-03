# coglet-brane

A bounded, pure-Rust, `#![no_std]` (alloc only) evaluator for a single tick
(`T=1`) of a flattened `ClosedJaxpr` micro-brane. This is Slice 7 of the
loopy-borrows design (`docs/plans/2026-12-02-loopy-borrows-design.md`). The ideas
come from Loopy's `brane_vm.rs`. No code is ported.

```rust
let policy = BranePolicy::load(program_json, weights_brn1)?;
let (logits, next_carry) = policy.step(&input, &carry)?;
```

`BranePolicy` is immutable. The caller owns the carry. Persist carries in
`SurfaceState` with `carry_to_bits`/`carry_from_bits`, which use integers only
and canonicalize NaNs.

## Format v1

- **Program** (JSON, `deny_unknown_fields`). It contains `input_shape`,
  `carry_shape`, `const_shapes`, and SSA `eqns` over slots ordered
  `[input, carry, consts..., eqn outputs...]`, plus the `logits` and
  `next_carry` slot indices. The supported primitives are `add`, `sub`, `mul`,
  `max`, `select`, `exp`, `tanh`, `logistic`, `dot_general` (2-D, contracting
  `[1]×[0]`), `concatenate`, `reshape`, `broadcast_in_dim` and `slice`.
  Elementwise operations accept only an exact shape or a rank-0 scalar.
  Everything else uses `broadcast_in_dim`. Load refuses unknown primitives,
  irrelevant non-default params, bad SSA references and shape mismatches.
- **Weights** (`BRN1`). Little-endian tensor count, then each tensor's
  `[dtype(1=f32, 2=f16), rank, 0, 0]` header, dims and data. Trailing bytes
  refuse. f16 decoding uses integer operations only and handles subnormals.

## Determinism

Each operation rounds to f32 and canonicalizes NaN to `0x7fc00000`. Evaluation
uses no `mul_add`, platform libm, intrinsics, threads, clocks or RNG. `exp` uses
a fixed range reduction plus a degree-7 polynomial, and `tanh`/`logistic` are
derived from it. Coefficients and evaluation order are part of format v1.
`dot_general` accumulates sequentially in index order.

## Hard limits (checked at load, before allocation/execution)

| Limit | Value |
|---|---|
| Program bytes | 256 KiB |
| Weight bytes | 4 MiB |
| Elements per tensor | 262,144 |
| Total elements (all slots) | 1,048,576 |
| Work units (`dot_general` MACs + outputs) | 4,194,304 |
| Equations / constants | 1,024 each |
| Rank | 4 |

## Tests

- `tests/primitives.rs`: per-primitive semantics, NaN canonicalization, carry
  bits, and refusal of unknown primitives.
- `tests/fixture.rs`: an 8-step reference GRU (`fixtures/gru.json`, with exact
  dyadic f16/f32 weights) must reproduce `fixtures/golden.json` bit for bit.
  The ignored `timing` test is the `<5 ms`/step release gate:
  `cargo test --release -p coglet-brane --test fixture timing -- --ignored --nocapture`.
- `../coglet-engine-wasmtime/tests/brane_cross_engine.rs`: compiles
  `examples/replay.rs` to `wasm32-wasip1`,
  admits it through the R3 transform (`coglet_transform::rewrite`), and requires
  native, WAMR and Wasmtime to match the golden words bit for bit.
  Run `cargo test --locked -p coglet-engine-wasmtime --test brane_cross_engine`.
  The native engines and transform are test dependencies of that harness only;
  brane remains a dependency-free internal leaf even in its dev-dependency graph.

The `replay` example is a test-only Engine-ABI wrapper. It is not an installed
fast-loop coglet. Embedding in `coglets/fast-loop` and carry-preserving hot-swap
(design §5.3) are follow-ups.

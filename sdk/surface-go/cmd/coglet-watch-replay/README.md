# coglet-watch-replay

Offline replay of one explicit watch AST over an ordered local snapshot trace.
This command calls the existing Go SDK `EvaluateWatchExpr` with the preceding
snapshot as `Changed` history. It emits values only: no wake requests, kernel
lookup/discovery, law installation, live dispatch, model/provider calls, clocks
or credential access. No kernels are registered; an evaluated `Call` refuses
with `missing kernel`. Short-circuit behavior is the SDK's, including unevaluated
calls. This implements only the recorded Go AST replay slice of the broader
watches-and-pinned-laws idea, not watches or pinned laws as a whole.

## Run

From `sdk/surface-go`, supply two existing regular JSON files:

    go run ./cmd/coglet-watch-replay --expr expr.json --trace trace.json

`expr.json` is the shipped SDK watch AST, for example:

```json
{"op":"Changed","expr":{"op":"Read","pointer":""}}
```

`trace.json` is a nonempty JSON array in caller-defined order:

```json
[false,false,true]
```

Stdout is one compact JSON array and a newline:

```json
[false,false,true]
```

There is one value per input snapshot, not a boolean-only wake decision. For
example, a root `Read` may emit objects. The first snapshot has no history;
subsequent snapshots always have the preceding recorded value, including JSON
`null`. Thus the example AST with `[null,null,false,null]` emits
`[false,false,true,true]`. There is no implicit initial snapshot or sorting.

## Bounds and refusals

- AST file: at most 1 MiB. Trace file: at most 4 MiB and 256 snapshots.
- Empty traces, trailing values and non-array traces refuse. Files are opened
  read-only; final-component symlinks and nonregular files refuse. Parent path
  resolution is ordinary local filesystem resolution, not a sandbox.
- All AST and snapshot validation is delegated to the existing SDK, including
  duplicate fields, Unicode, depth, node count and integer semantics. Each
  evaluation's AST/current/previous combined bytes must fit the SDK's 1 MiB cap;
  its decoded node cap is 16,384, value depth is 64 and JSON decoder depth is 192.
- `--operations N` sets the per-step SDK operation ceiling (default and maximum
  1,000,000, zero permits no evaluation). There are at most 256 evaluations, so
  total evaluator operations are at most 256,000,000. No unbounded callbacks run.
- The SDK caps each materialized result at 65,536 bytes. Aggregate stdout,
  including array punctuation and newline, is capped at 1 MiB.
- All input and evaluations finish before stdout is written. Any input,
  evaluation or limit refusal exits nonzero with empty stdout and one sanitized
  stderr category: `invalid input`, `limit exhausted`, or `missing kernel`.
  Paths, private payloads, parser diagnostics and kernel names are not echoed.
  An OS output-write failure reports `output failed`; bytes already accepted
  by an external output sink cannot be rolled back.
- The command never modifies inputs or creates sidecars. Concurrent mutation
  of input files is outside the replay contract; use stable recorded files.

## Test

    go test ./cmd/coglet-watch-replay -count=1

The named subprocess tests include `TestCommandReplaysChanged`,
`TestCommandPreservesHistoryDistinction`, `TestCommandUsesSharedCorpus`,
`TestCommandRefusesAtomically`, and `TestCommandReadOnly`. The shared corpus is
consumed directly from `sdk/fast-loop/tests/fixtures/exprs.json`.

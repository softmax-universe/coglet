# Offline watch wake replay

Run from the repository root with Python 3.10+ (stdlib only):

```sh
python3 -B -m tools.offline.watch_replay observations.jsonl --config watches.json
python3 -B -m unittest tools.offline.tests.test_watch_replay -v
```

This is a read-only proposal report over supplied recordings. It does not install
rules, persist runtime state, execute laws, call a model, or dispatch actions. The
standing-rule owner remains `sdk/fast-loop/src/watches.rs`. Expressions reuse the
Python Surface SDK evaluator, loaded from its fixed repository source without
importing the transport package dependencies. There is no kernel registration,
module path, executable source, or callback option. A reached `Call` refuses with
`missing kernel: <name>`; evaluator short-circuit semantics are unchanged.

## Input and sampling

`watches.json` contains exactly `watches`, a list of 1–64 entries. Each entry has
exactly `name`, `expr`, `every`, `epsilon`. Names are unique, 1–64 ASCII letters,
digits or `_.:-`. Expressions use the existing JSON AST:

```json
{"watches":[{"name":"hungry","expr":{"op":"Read","pointer":"/hungry"},"every":2,"epsilon":0}]}
```

`observations.jsonl` has exactly `tick` and `observation` per physical LF-delimited
record. Any integer-only JSON snapshot is allowed (including null):

```jsonl
{"tick":0,"observation":{"hungry":false}}
{"tick":1,"observation":{"hungry":true}}
{"tick":2,"observation":{"hungry":true}}
{"tick":4,"observation":{"hungry":true}}
```

This fixture proposes exactly `{"tick":2,"reason":"watch:hungry","score":510}`.
The first tick may be zero or any unsigned 64-bit integer. Subsequent ticks must
strictly increase; duplicate/regressed ticks refuse, gaps do not synthesize
observations. A watch samples when `tick % every == 0`, not every N records or
wall-clock seconds. `every` is a positive unsigned 64-bit integer.

`Changed` compares with the immediately previous input record, even if it was not
sampled. With no prior record it returns false. Scores are strict booleans
(true = 510, false = 0), or integer thousandths in 0–1000, never floats or Python
truthiness. `epsilon` is integer thousandths in 0–1000; above means strictly `>`.
The initial above state is false. Only a sampled false-to-true edge proposes a
wake; continued sampled highs are suppressed until a sampled low rearms it.
Unsampled records update the prior observation but not the above state.
Simultaneous edges emit separate wake metadata in configuration order; nothing
selects or schedules model work.

## Bounds, refusal and evidence

The config is at most 64 KiB; JSONL at most 4 MiB / 10,000 records / 64 KiB per
line. Both must be strict UTF-8 with unique object keys and integer-only numbers.
Files must be regular files; `-` reads bounded stdin for observations. Input files
are never rewritten. Full AST admission includes unsampled/unused branches.

Each observation has one shared operation meter (default/cap 1,000,000), covering
JSON admission, all sampled expression evaluations, per-watch iteration and
proposal serialization. Each evaluator call retains its own limits too: 256 KiB
aggregate input, 16,384 nodes, depth 64, 64 KiB intermediate/output values. The SDK
`evaluate(..., budget=Budget(...))` option supplies the shared meter; omitted
budgets preserve independent-call behavior. Charges are retained on refusal.

Per-observation proposal arrays share a 64 KiB serialized output allowance,
including `[]` and JSON escaping. `--operations N` and `--output-bytes N` may
lower, but not raise, those ceilings. The entire report is at most 2 MiB. All
limits are finite; output is buffered. Any malformed observation, missing reached
kernel or exhausted budget returns exit 2 with a diagnostic on stderr and empty
stdout, never a partial report. No continuation state is exported after refusal.

Success returns exit 0 with one canonical JSON report containing `wakes`, count,
score scale, limits, version and SHA-256 digests of the exact config/JSONL input
bytes (including whitespace). `digest` hashes the compact, sorted-key, ASCII JSON
report without the `digest` field and without a trailing newline. Replaying the
same bytes and limits produces byte-identical stdout. These are offline evidence
digests, not runtime `State::digest()` or proofs of live rule installation.

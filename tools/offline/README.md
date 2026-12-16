# Offline reports

Run from the repository root with Python 3 and the standard library.
Keep `-B` to prevent Python from writing bytecode caches on first import.
Supply local recordings you are authorized to inspect. These commands read
inputs without contacting providers or running the runtime. Keep reports
private and redirect output to a separate file so the shell cannot truncate
your input.

```sh
python3 -B -m tools.offline --help
python3 -B -m tools.offline decision box --help
python3 -B -m tools.offline replay tools/offline/synthetic.jsonl
python3 -B -m tools.offline replay --compare tools/offline/synthetic.jsonl --ceiling-a 90 --ceiling-b 80
python3 -B -m unittest discover -s tools/offline -v
```

Append a command below to `python3 -B -m tools.offline`. Each guide includes
the input schema, limits, examples and interpretation.

| Command | What it measures |
| --- | --- |
| [decision box](box.md) | Exact box overlap and localization coverage |
| [decision calibration](calibration.md) | Confidence bins and routing coverage against labeled outcomes |
| [decision composite](composite.md) | Weighted rankings of normalized Score and Noul answers |
| [decision eval](eval.md) | Worst pick across forward and reverse orders using `correct` |
| [decision order](order.md) | Agreement and position following across original and reversed orders using `expected` |
| [decision noul-screen](noul-screen.md) | Hypothetical calls at supplied raw probability thresholds |
| [cost step](step.md) | Measured step and event-to-effect latency, excluding warmup |
| [cost prefix-cache](prefix-cache.md) | Before/after prompt reuse and recorded cache usage |
| [cost tool-overhead](tool-overhead.md) | Supplied tool catalog token counts within a time window |
| [replay](replay.md) | Context decisions under one ceiling or a comparison of two policies |
| [journal-query](journal-query.md) | Public events in an explicitly exported ABI archive |
| [narrator-reflect](narrator-reflect.md) | Recorded, range-bound reflections into caller-owned state and exact planning input |

Reports go to stdout and diagnostics to stderr. Check the exit status before
using results. Single-policy replay streams decisions as it reads and emits
its final aggregate only on success. Comparison validates the complete trace
before emitting one report.

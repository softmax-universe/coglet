# Compare step-cost recordings offline

Run from the repository root (Python standard library only):

```sh
python3 -B -m tools.offline.step_compare \
  --before docs/evidence/step-cost/linux-worker-a2-10hz.jsonl \
  --after docs/evidence/step-cost/linux-worker-a2-10hz.jsonl \
  --expected-steps 100
```

The command emits one JSON object only after both recordings validate. The example
compares a recording with itself: zero deltas prove executable composition only,
not an improvement or new runtime measurement. No provider or live runtime runs.

`before` and `after` retain separate provenance, warmup and measured counts,
measured-only nearest-rank p50/p99/max in integer nanoseconds, and missed-slot
numerator/denominator. `delta_ns` is signed integer **after minus before** for
both `step_ns` and `event_to_effect_ns`. Counts may differ; samples are never
pooled or paired. Warmup is excluded independently. `--expected-steps` is a
minimum measured count applied separately, not a pairing requirement.

`provenance_differences` explicitly flags source commit, host and run ID changes;
the complete values remain in each report. Host/source differences are allowed,
not controlled away. Schema, engine, workload, coglet count and rate must match;
the existing frozen v1 validator currently permits only WAMR,
`stateful-runtime-v1`, one coglet and 10 Hz. Nothing changes those constraints,
the rate/budget, or the producer, validator or schema.

The output is `descriptive_not_qualification`. Even a negative delta is not a
paired or causal improvement, a capacity claim, or a class-budget qualification.
This tool does not close the broader [measurement idea](../../docs/ideas/per-step-cost-and-snapshot-start.md).

Each input must be a regular file, at most 16 MiB, 10,000 physical records and
8,192 bytes per line. Existing offline JSON bounds limit nesting to four levels,
32 containers per line and 16-character integer tokens before the frozen step
validator runs. Unknown extension fields are subject to the same bounds.
Retained timings, parsing work, sorting and output are bounded; output is capped
at 128 KiB. Files are read only. A malformed tail, incompatible configuration,
unreadable input or exceeded limit returns nonzero with no partial stdout and a
generic diagnostic that does not echo input payloads or paths. Successful reports
deliberately contain their provenance; treat them as sensitively as their inputs.

Tests (synthetic fixtures are not runtime measurements):

```sh
python3 -B -m unittest tools.offline.tests.test_step_compare tools.offline.tests.test_step -v
```

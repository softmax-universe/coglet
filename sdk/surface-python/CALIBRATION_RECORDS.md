# Caller-owned calibration records

Import `CalibrationChoice`, `CalibrationScore`, and `collect_calibration_records`
from `coglet_surface.calibration_records` (no package-root export). This opt-in,
pure helper bridges already recorded local `ChoiceAnswer` and `ScoreAnswer`
objects into the [existing offline calibration format](../../tools/offline/calibration.md#explicit-records).
It does not implement the broader [typed-decision learning loop](../../docs/ideas/typed-decisions-system-one.md#4-learning-loop).

## Executable synthetic example

From the repository root, choose a new output directory. These shell commands,
not the collector, write files:

```sh
mkdir calibration-example
PYTHONPATH=sdk/surface-python python3 sdk/surface-python/examples/calibration_records.py > calibration-example/decisions.jsonl
python3 -c 'import json; print(json.dumps(dict(decision_id="choice", question="route.v1", correct=True))); print(json.dumps(dict(decision_id="score", question="route.v1", correct=False)))' > calibration-example/outcomes.jsonl
python3 -B -m tools.offline decision calibration --decisions calibration-example/decisions.jsonl --outcomes calibration-example/outcomes.jsonl
```

The example supplies a `CalibrationChoice(decision_id, question, menu, answer)`
and `CalibrationScore(decision_id, question, scale, answer)` in a plain list.
Both use explicit synthetic IDs and existing `LegalMenu` / `ScoreScale` objects;
candidates are never invoked. Answers retain reported confidence 800000 and
850000 even though their recorded choices are not distribution maxima. The
explicit external outcomes give bin mean confidence 825000, observed accuracy
500000 and calibration error 325000. Sharing `route.v1` is intentional here to
exercise one bin; real questions should share an identity only when they have
the same semantics.

For an unknown-label report, supply an empty outcomes file instead. Missing
outcomes and explicit `correct: null` remain unknown, not wrong. Adding an
unlabeled 890000-confidence decision to the labeled pair lowers coverage to
666667 without changing accuracy, labeled mean confidence or error. The
collector never computes these statistics or creates any outcome labels.

## Contract and bounds

- Accept a plain list/tuple with 0..8192 exact `CalibrationChoice` /
  `CalibrationScore` records. No arbitrary iterators, subclasses, callbacks or
  input mutation. Empty input returns empty text.
- Supply the exact existing `LegalMenu` / `ScoreScale` and `ChoiceAnswer` /
  `ScoreAnswer` classes, not JSON, wire results or a new result format. Existing
  selectors validate at threshold zero. Valid ties, zero/low confidence and
  non-argmax choices/ordinals are preserved, not filtered or relabeled.
- Decision IDs identify individual answered questions and must be unique across
  the whole batch, even across distinct question identities. Both identities
  are case-sensitive, unnormalized strings of 1..256 Unicode scalar characters
  (not 256 UTF-8 bytes). Use explicit versioned question IDs when semantics
  change; semantic version reuse cannot be detected by the helper.
- Return JSONL text, sorted by decision ID with sorted keys and a newline per
  object. Every row has exactly `decision_id`, `question`, and
  `confidence_millionths`. No payloads, candidates, answer labels, ordinals,
  distributions, timestamps, usage, inferred correctness or outcome labeling.
- Output is capped at 8 MiB including newlines and JSON escaping. Refuse
  duplicates, malformed/failed answers (including backend Exception objects),
  wrong types and overlimits with `ValueError`. A late refusal returns no
  partial result and writes nothing. Diagnostics do not echo input payloads.

The collector does no filesystem/network I/O, discovery, model invocation,
calibration computation or automatic prompt injection. All supplied data must
already be caller-authorized for this use and export. Identities are explicit
output, not anonymization. Nothing authenticates provenance/freshness or grants
authority; caller legality, disclosure, grants, confidence routing and eventual
effect checks remain independent.

## Tests

```sh
cd sdk/surface-python
PYTHONPATH=. python3 -m pytest tests/test_calibration_records.py
PYTHONPATH="$PWD" python3 -m pytest
cd ../..
python3 -B -m unittest tools.offline.tests.test_calibration -v
```

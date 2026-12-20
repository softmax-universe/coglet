# Local ordered Score utilities

`coglet_surface.score` is an optional, pure local utility. Import it **directly**:

`from coglet_surface.score import ScoreAnswer, ScoreResult, ScoreScale`

It is **not** re-exported from `coglet_surface` (`__init__.py` is owned separately).
It is not a guest SDK, provider integration, public wire type, or new capability.
Callers supply an already-recorded `ScoreAnswer`, or an `Exception` instance for a
backend error. The helpers never call providers, fetch credentials, retry, invoke
callbacks, or execute effects. Legality, grants, recording provenance, fallback
policy, and eventual effects remain with the caller.

As in host `crates/coglet-llm/src/decide.rs` and Go `sdk/surface-go/score.go`,
`ScoreScale` snapshots **2..255** distinct nonempty **exact Unicode scalar**
labels of at most **1024 UTF-8 bytes**. Labels are not normalized or sorted.
Ordinals are **zero-based**. A Score distribution must be a plain `dict` covering
exactly those labels and summing to **1,000,000** integer millionths.

The recorded ordinal is used as-is: there is **no implicit argmax**. Backend
`confidence` need not equal the selected level's probability and is not a claim
of measured calibration. Threshold **equality succeeds**. Invalid configuration
raises `ValueError`; malformed answers, backend errors, and low confidence
return `Escalation` with a reason. A fallback never silently chooses level 0.

Run this self-contained example locally with `uv run python` from this directory.
The recorded answer is caller-supplied and performs no I/O:

```python
from coglet_surface.decision import Escalation
from coglet_surface.score import ScoreAnswer, ScoreResult, ScoreScale

scale = ScoreScale(("low", "high"))
recorded = ScoreAnswer(
    score=1,
    probabilities={"low": 250_000, "high": 750_000},
    confidence=900_000,
)
result = scale.select(recorded, threshold=800_000)
assert isinstance(result, ScoreResult)
assert result.ordinal == 1 and result.label == "high"
# Caller would now revalidate policy/grants before any separate action.

low = scale.select(recorded, threshold=950_000)
assert isinstance(low, Escalation)
# Caller explicitly chooses a safe baseline or requests escalation.

# Ordinal is not inferred from the distribution; confidence need not match it.
mismatch = scale.select(
    ScoreAnswer(0, {"low": 100_000, "high": 900_000}, 800_000),
    threshold=800_000,
)
assert mismatch == ScoreResult(0, "low", 800_000)
```

`tests/test_score.py` exercises cardinality, Unicode scalar identity, snapshot
ownership, threshold equality, malformed answers, and exact distribution coverage.

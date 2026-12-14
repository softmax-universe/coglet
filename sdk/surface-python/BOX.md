# Local Box validation and confidence routing

The `coglet-surface` package (Python >=3.11, hatchling build, uv toolchain)
provides this optional value-only helper via `coglet_surface.box`. Import the
module directly; it does not add top-level exports, generated types, a wire
schema, a capability, or a provider binding. This implements local validation
and routing only, not model grounding accuracy or provider support.

## Coordinate and probability semantics

The caller must supply image width, height, and `PIXEL_EDGES_HALF_OPEN` explicitly.
The only supported convention is exact integer pixel edges with origin at the
top-left, x increasing rightward, y increasing downward. A rectangle covers
`[left, right) × [top, bottom)`: `0 <= left < right <= width` and
`0 <= top < bottom <= height`. The full image and a single pixel are valid.
These are edges, not pixel-center coordinates, normalized fractions, inclusive
endpoints, or `(x, y, width, height)`. No units are inferred or converted and
nothing is clamped, rounded, swapped, or repaired. Convert an unambiguous external
record separately before calling; refuse ambiguous units rather than guess.

Dimensions must be exact positive integers <= `MAX_IMAGE_DIMENSION` (`2**31-1`).
This keeps edges/differences in signed 32-bit and the maximum image area below
`2**63`, without multiplication during admission or overflow/wrapping. Bools,
floats (even integral floats), strings, and integer subclasses are not accepted.
Confidence and threshold reuse `decision.probability_millionths`: exact integer
millionths in 0..1,000,000, inclusive. NaN, infinity, floats, bools and out-of-range
values refuse. Equality with the threshold selects, including thresholds 0 and
1,000,000. Confidence is recorded/reported confidence, not calibrated accuracy.

## Usage

```python
from coglet_surface.box import (
    BoxAnswer, BoxSelection, PIXEL_EDGES_HALF_OPEN, Rectangle, route_box,
)
from coglet_surface.decision import Escalation, EscalationReason

recorded = BoxAnswer(Rectangle(10, 20, 110, 80), 900_000,
                     question_id='target', request_id='image-7')
config = dict(width=640, height=480, coordinates=PIXEL_EDGES_HALF_OPEN,
              threshold=900_000, question_id='target', request_id='image-7')
result = route_box(recorded, **config)
assert result == BoxSelection(Rectangle(10, 20, 110, 80), 900_000)
assert route_box(recorded, **config) == result  # deterministic replay
assert route_box(recorded, **{**config, 'threshold': 900_001}) == Escalation(
    EscalationReason.LOW_CONFIDENCE)
# Inspect result explicitly. Caller chooses any fallback/escalation separately.
# A selected rectangle is NOT permission to click, crop, send, or disclose data.
```

Invalid caller configuration raises `ValueError`, even when the answer is absent.
Recorded answers must be exact `BoxAnswer` and `Rectangle` records (not arbitrary
mappings or subclasses); fields are validated at routing, not construction.
Missing/malformed answers, invalid geometry/confidence, or binding mismatches
return `Escalation(INVALID_ANSWER)`. An `Exception` instance returns
`Escalation(BACKEND_ERROR)` without being raised or inspected. Valid geometry
below threshold returns `Escalation(LOW_CONFIDENCE)`; malformed geometry is never
hidden by low confidence. No callback, fallback, provider call, or effect runs.

Optional question/request IDs are nonempty UTF-8 labels of at most 1024 bytes.
When an expected ID is supplied to `route_box`, the answer must carry the exact
same ID; missing or wrong IDs refuse. Without an expected ID, no association is
inferred, though any recorded ID is still validated. Label comparison is only
consistency checking: the caller owns recording provenance, association with the
correct image/question/request, current legality/grants, and eventual effects.

Inputs remain unchanged; a selection contains a fresh frozen validated rectangle.
The helper neither authenticates recordings nor protects against trusted Python
code mutating records concurrently. It is input hygiene, not a sandbox.

## Local acceptance

From the repository root (install the package's existing dependencies first):

```sh
python3 -m unittest discover -s sdk/surface-python/tests -p test_box.py -v
```

Tests execute this example, exercise tables of malformed values, exact bounds,
maximum dimensions/overflow, binding and threshold equality, and exhaustively
check small-image geometry against the documented predicate with unchanged
inputs and deterministic repeated evaluation. The existing full suite remains
`uv run --locked pytest` from `sdk/surface-python`.

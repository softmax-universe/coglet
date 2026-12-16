# Recorded host Noul results

`coglet_surface.recorded_noul` is an optional, pure local decoder. Import it
**directly**; it is not re-exported from `coglet_surface` and adds no wire
format, schema, capability, provider call or guest SDK.

It consumes the exact bytes returned by the host
`coglet-llm::decide::Journal::replay_bytes` (`crates/coglet-llm/src/decide.rs`):
compact JSON `{"answers": {...}, "usage": {...}}`, where a Noul answer is
`{"kind":"noul","noul":<integer millionths of P(true)>}`. It selects one named
Noul answer and then applies the existing `noul_screen.screen_noul` policy to
that **raw P(true)** (not `max(P(true), P(false))` certainty): proceed iff
`P(true) >= threshold`, inclusive.

```python
from coglet_surface.noul_screen import ScreenFallback, ScreenProceed, ScreenSkip
from coglet_surface.recorded_noul import (
    RecordedNoul, decode_recorded_noul, screen_recorded_noul,
)

# Bytes exactly as the host serializer emits them for a batched request
# (sorted keys, integer millionths, required usage metadata).
recorded = (
    b'{"answers":{"gate":{"kind":"noul","noul":870000},'
    b'"pick":{"choice":"a","confidence":600000,"kind":"choice",'
    b'"probabilities":{"a":600000,"b":400000}}},'
    b'"usage":{"cost_microunits":34,"input_tokens":12}}'
)
assert decode_recorded_noul(recorded, 'gate') == RecordedNoul(870_000, 12, 34)
assert screen_recorded_noul(recorded, 'gate', threshold=870_000) == ScreenProceed(870_000)
assert screen_recorded_noul(recorded, 'gate', threshold=870_001) == ScreenSkip(870_000)

# Anything undecodable, absent or failed is an explicit fallback, never proceed.
assert screen_recorded_noul(recorded, 'pick', threshold=0) == ScreenFallback()
assert screen_recorded_noul(recorded, 'missing', threshold=0) == ScreenFallback()
assert screen_recorded_noul(RuntimeError('backend failed'), 'gate', threshold=0) == ScreenFallback()
assert not screen_recorded_noul(recorded[:-1], 'gate', threshold=0)
# The caller still checks correlation, freshness, legality and grants before
# any separate downstream call. Proceed is a recommendation, not permission.
```

## Contract

- The host record has **no request ID**. The caller owns correlation with the
  original request, freshness, legality and grants; nothing is authenticated
  and no binding is invented. Usage is validated and returned, never used for
  authority or spend decisions.
- Bounds are checked before parsing: input must be `bytes` of at most
  1,048,576 bytes (the host record limit). The question name is a nonempty
  UTF-8 label of at most 256 bytes; so are answer names. Choice values and
  Choice/Score probability labels allow up to 1024 UTF-8 bytes. At most 32 answers
  and a bounded JSON object count are accepted. Before JSON materialization, a
  linear scan bounds objects, depth and escaped string lengths and refuses arrays;
  decoded labels are then checked against the UTF-8 byte limit.
- Strict refusal: invalid UTF-8, leading/trailing bytes (including whitespace),
  duplicate JSON fields at any level, unknown or missing fields in the root,
  usage and every answer, unknown kinds, `bool`, float, signed, exponent or
  nonfinite numbers, P(true) outside 0..1,000,000, usage outside `u64`, an
  absent selected question and a selected answer that is not `kind: noul`.
  Unselected answers (Choice/Score/Noul) are shape-checked only, never routed.
- `decode_recorded_noul` raises `ValueError`; there is no partial result.
  `screen_recorded_noul` returns `ScreenFallback` instead, also for an
  `Exception` instance standing for a backend/journal failure (not raised or
  inspected). Invalid `question`/`threshold` raises `ValueError`.
- Input bytes and caller values are never modified; there are no callbacks,
  I/O, model calls, retries or effects. Reuses `screen_noul` and
  `probability_millionths` unchanged, so defaults are not altered.
- This is input hygiene for recorded bytes, not provenance or calibration
  evidence, and not a sandbox against trusted Python mutating objects.

`tests/test_recorded_noul.py` executes the example above, uses bytes generated
by the actual host `Journal::replay_bytes` serializer, and covers the negative
cases:

```sh
cd sdk/surface-python && uv run --locked pytest -q tests/test_recorded_noul.py
```

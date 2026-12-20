# Caller-owned pre-expiry prefix compaction

Import `coglet_surface.prefix_compaction` directly. This opt-in pure value API
does not change package exports, planning prompts, catalogs, overhead utilities,
or any live adapter. It implements only the staged-prefix portion of idea #659,
not the broader trimming, cache-tiering, tool-deferral or benchmarking proposal.

## Example

```python
from coglet_surface.prefix_compaction import (
    Occupancy, PrefixController, PrefixDecision, ProducedSummary,
)

prefix = "old α\nKEEP\n"
state = PrefixController.create(
    prefix, cut_bytes=len("old α\n".encode("utf-8")),
    now_ms=10, trusted_expires_ms=100, hard_ceiling_bps=9000,
)
job_input = state.binding.input  # Exact cut text, for caller-owned processing.
# Summary production is outside this module; this example supplies literal text.
state = state.stage(11, ProducedSummary(state.binding, "digest\n"))
warm = state.observe(99, Occupancy(89, 100))
assert warm.decision is PrefixDecision.PRESERVED
assert warm.prefix.encode("utf-8") == prefix.encode("utf-8")
state = warm.controller  # Always retain returned state, including warm observations.
result = state.observe(100, Occupancy(89, 100))
assert result.decision is PrefixDecision.ACTIVATED
assert result.prefix == "digest\nKEEP\n"
state = result.controller
assembled = result.prefix + "latest caller-owned volatile tail"
restart_value = state.snapshot()  # JSON-compatible dict; caller stores it.
state = PrefixController.restore(restart_value)
assert state.observe(100, Occupancy(89, 100)).decision is PrefixDecision.NEEDS_SUMMARY
```

## Contract

- State and nested values are immutable. Methods return new values; refusal
  raises `ValueError` and leaves the original state unchanged. No ambient clock,
  I/O, summarizer, provider call, keepalive or automatic persistence exists.
- Logical milliseconds, expiry and occupancy are trusted caller observations,
  not proof of a cache hit, token savings or permission to disclose any text.
  Counts use one consistent caller-selected unit; this API does not estimate tokens.
- Warm prefix bytes remain identical while `now_ms < expires_ms` and
  `used * 10000 < capacity * hard_ceiling_bps`. Activation eligibility is inclusive:
  `now_ms >= expires_ms` OR occupancy at/above the ceiling. Equal times are valid;
  regressing times are refused. `set_expiry` updates only expiry/time and retains
  staged work; expiry is allowed to be in the past.
- `stage` never changes the prefix, even when eligible. One staged job is allowed;
  a second is refused, not overwritten. Jobs bind exact prefix bytes, byte cut
  and generation. At eligibility, `observe` replaces exactly the cut with supplied
  summary text, retaining the suffix verbatim, consumes the job and increments
  generation. Old work cannot be reused even after byte-identical replacement.
  A subsequent generation may stage new work explicitly.
- `NEEDS_SUMMARY` preserves the prefix if eligible but no summary exists. It
  neither fabricates a summary nor claims a ceiling-sized prompt is safe to send.
- Cuts are nonzero UTF-8 byte boundaries, including the full prefix. Strings
  must contain valid Unicode scalars. Equality is byte equality, not Unicode
  canonical equivalence; composed/decomposed spellings are different bindings.
- Times/counts/generation are exact unsigned 64-bit integers (not bool/float).
  Capacity is positive; used cannot exceed capacity. Ceiling is 1..10000 basis
  points. Prefix is at most 192 KiB; summaries are nonblank, at most 16 KiB and
  6000 Unicode scalars. Replacement plus suffix must fit the prefix bound.
  Generation exhaustion refuses new staging. Integer comparisons do not round.
- Snapshots are fresh version-1 dictionaries. Restore rejects missing/unknown
  fields, invalid types/bounds, invalid UTF-8 cuts, changed source suffixes,
  inconsistent initial generation and mismatched staged work. Activated cuts
  must satisfy summary bounds. Snapshots are not authenticated: edits yielding
  another valid state cannot be detected. Store snapshots with the caller's
  corresponding prompt state and trust/integrity controls; caller values confer
  no authority. This module does not parse unbounded JSON input.
- Returned `Observation.prefix` is for explicit caller assembly with the current
  tail. Source changes require a new controller; the helper neither tracks source
  promotions nor mutates archives, planning prompts or existing prompt defaults.

## Offline acceptance

```sh
uv run --project sdk/surface-python --locked pytest sdk/surface-python/tests/test_prefix_compaction.py -q
```

Tests exercise exact warm bytes, inclusive expiry/ceiling, missing work, binding
and generation refusals, UTF-8 boundaries and canonical inequivalence, clock and
occupancy atomicity, bounds, immutable values, restart and corrupt snapshots.
These tests do not demonstrate provider cache behavior or live integration.

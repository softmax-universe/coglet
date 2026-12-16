# Caller-owned outcome-weighted retrieval influence

Import explicitly from `coglet_surface.influence`. This is the opt-in retrieval
influence component of the [MemCryst idea](../../docs/ideas/minimal-invoke-harness-and-memcryst-skill-coevolution.md),
not the full recursive-invoke or memory/skill coevolution proposal.

`Ledger` is an in-memory helper over already-authorized candidate pairs supplied
by the caller. It has no provider, network, reader lookup, persistence, clock,
capability inference or automatic prompt insertion. It cannot add candidates,
rewrite text/provenance, authorize access, or discover records. The caller owns
record payloads and must serialize access (no concurrent mutations).

## API and bounds

- `Candidate(id, revision)` and `Ranked(id, revision, weight_ppm)` are immutable
  metadata. `rank(list_or_tuple)` returns all supplied pairs sorted by weight
  descending, then opaque ID ascending; unknown revisions weigh zero.
- `serve(episode, candidates)` ranks and binds exactly those pairs to a strictly
  increasing positive u64 episode. Empty serves refuse; empty ranks succeed.
- `record_outcome(episode, id, revision, score_permille)` accepts integer scores
  from -1000 to 1000. It returns `Feedback.APPLIED` or `Feedback.DUPLICATE`.
  Different feedback for the same pair/episode refuses with `conflict`.
- Weight is `trunc_toward_zero(sum_permille * 1000 / (count + 4))`. No floating
  point is used. `boosted_score(base_u64, weight_i64)` provides the Rust reference's
  saturating relevance multiplier, clamped to 0.5–1.5 of base relevance.
- Serving a newer revision resets that record's tally. Serving an older revision
  refuses. Feedback for a superseded, previously unscored revision refuses as
  `stale`; an already accepted exact repeat remains duplicate, matching Rust's
  duplicate-before-stale precedence. Wrong served revision refuses separately.
- At most 8 distinct IDs per call/episode, 128 UTF-8 bytes per nonempty ID (no
  Unicode control characters), 2048 tracked records, 256 retained episodes,
  1,000,000 outcomes per record revision, and 1 MiB canonical snapshot bytes.
  Integer inputs are exact Python ints (not bool/float); revisions are positive
  u64. Iterators/subclasses/custom callbacks are not accepted as candidate lists.
- Old episodes evict FIFO, retaining `evicted_through` and all folded weights.
  Evicted feedback refuses; episode numbers can never be reused. To make room
  at the record ceiling, only unscored records with no retained reference prune.
- Every refusal is atomic, including byte/record limits and revision changes.
  `InfluenceError.code` identifies refusal; `.detail` describes invalid/limit
  fields. IDs, scores and finite container bounds validate before sorting/copying.
  State/work is bounded by the constants above; JSON output is incrementally
  capped before publication. Text/provenance are never copied into the ledger.

`encode()` returns canonical v1 UTF-8 JSON bytes compatible with
`sdk/memory/src/influence.rs`: fixed field order, ID maps sorted, numeric episode
order, compact separators. `Ledger.decode(bytes)` checks byte and nesting bounds
before parsing, rejects floats/nonfinite values/duplicate or extra keys, checks
integer ranges, served revisions, retained outcomes and folded residual bounds,
and requires byte-for-byte canonical re-encoding. It creates a new instance only
on success. `digest()` is the reference FNV-1a replay checksum, not a security hash.
Snapshots are caller-owned data, not evidence of actual outcomes or authorization;
there is no filesystem integration or rollback protection across independently
chosen snapshots. Preserve the latest snapshot if anti-replay must survive a
caller-managed restart. No wire/ABI/security contract changes are involved.

## Fifty episodes, then explicit planning consumption

Run this offline example with `PYTHONPATH=sdk/surface-python python3` from the
repository root (the named test below executes the same integration):

```python
import json
from coglet_surface.influence import Candidate, Ledger
from coglet_surface.planning_prompt import PromptTail, StablePrompt

# These records have already passed the application's authorization checks.
records = {
    'a-unhelpful': {'text': 'Repeat the failed route.', 'source': 'caller/A'},
    'z-useful': {'text': 'Inspect the obstacle before moving.', 'source': 'caller/Z'},
}
original = json.dumps(records, sort_keys=True)
candidates = [Candidate(id, 1) for id in records]
ledger = Ledger()
assert ledger.rank(candidates)[0].id == 'a-unhelpful'
for episode in range(1, 51):
    ledger.serve(episode, candidates)
    ledger.record_outcome(episode, 'a-unhelpful', 1, -1000)
    ledger.record_outcome(episode, 'z-useful', 1, 1000)
ranked = ledger.rank(candidates)
assert [(r.id, r.weight_ppm) for r in ranked] == [
    ('z-useful', 925925), ('a-unhelpful', -925925)]
assert json.dumps(records, sort_keys=True) == original
# Application deliberately consumes the ranking; the helper injects nothing.
observations = [dict(id=r.id, revision=r.revision, **records[r.id]) for r in ranked]
planner = StablePrompt('planner', 'Plan using supplied observations.', ('move',), {})
request = planner.build(PromptTail(observations, [], ['reach target'], None))
assert json.loads(request['user'])['observations'] == observations
assert Ledger.decode(ledger.encode()).digest() == ledger.digest()
# No request is sent to a model or provider by this example.
```

## Named verification

`python3 -m unittest discover -s sdk/surface-python/tests -p test_influence.py -v`

Covers reference fixed integer/canonical-byte vectors, fifty-episode planning
consumption, revisions, unknown/unserved/evicted feedback, replay after restore,
duplicate/conflicting scores, extreme arithmetic, exact/max+1 input/state/byte
bounds, atomic refusals and malformed/noncanonical snapshots.

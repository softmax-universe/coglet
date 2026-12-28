# Opt-in multi-model Vote/Rank

`coglet_surface.vote_rank.VoteRank` fans out to exactly two or three explicitly
configured async model callbacks. It returns structured, inspectable ballots and
an optional second-round peer ranking. This host-side Python helper changes no
wire protocol, runtime policy, default model routing or existing decision API.
It is suitable for comparing ambiguous proposed cogent actions or verifying a
form field against caller-supplied evidence, **not authorizing submission**.

```python
from coglet_surface.vote_rank import Ballot, VoteRank, Voter

# Supply independent, authorized async gateway adapters. Each adapter parses its
# provider's structured output into Ballot(choice=<offered ID>, confidence=<int>).
# None is an explicit abstention, not a missing answer.
async def verify(question, first_adapter, second_adapter):
    engine = VoteRank(
        [Voter('model-one', first_adapter), Voter('model-two', second_adapter)],
        ['matches', 'does-not-match'], threshold=900_000, timeout=5,
    )
    result = await engine.decide(question)
    return result  # A recommendation; do not execute it automatically.
```

Callbacks receive immutable `VoteRequest(question, candidate_ids)`. Round one
requires a strict majority of **all configured models**, with every ballot valid
and at or above the caller's confidence threshold. Two models must agree. A
minority failure, timeout or low-confidence ballot refuses the whole round.
Malformed evidence precedes backend error, then timeout, then low confidence.
All abstentions return `ABSTAINED`; otherwise no majority returns `AMBIGUOUS`.
Confidence is self-reported, not a calibrated probability or agreement score.

Set `cross_rank=True` and supply every `Voter.rank` callback to enable round two.
It runs only after valid, confident, ambiguous voting, never after a failure,
majority or unanimous abstention. `RankRequest` includes the same question and
candidate IDs plus the **other** models' choices in configuration order, without
model identities or raw prose. Each callback must return
`PeerRanking(order=(...), confidence=...)`, a complete best-first permutation of
the offered IDs. Borda points are `candidate_count - 1 - position`. A result is
selected only if it has both a unique highest score and a strict majority of
first-place rankings. Ties and lack of consensus remain ambiguous; declaration
order never breaks a tie. Rankings compare the fixed offered candidates, not
new free-form proposals. This is not a guarantee of blind or independent peers.

`EnsembleResult` retains ballot/ranking cells in configured model order, the
round number, an explicit `Outcome` and an optional winner ID. Failed cells
retain only a typed outcome; exception text is not returned. Nothing is logged
or written. Existing gateways/recordings stay owned by the caller. For replay,
supply callbacks over caller-retained structured records instead of providers.

## Bounds and responsibility

- 2..3 distinct model IDs and 2..16 distinct candidate IDs; each ID <=1024 UTF-8
  bytes. Questions are nonempty and <=16384 UTF-8 bytes. Confidence is integer
  millionths in 0..1000000, never bool. No model discovery or automatic fallback.
- Exactly N callback invocations for voting and, when enabled and necessary,
  N for ranking: at most six invocations, no retries. Invocations within a round
  run concurrently; rounds run sequentially. No provider calls occur merely by
  constructing the helper or importing it.
- Each callback has a positive finite timeout <=30 seconds (10 by default).
  Adapters must be asynchronous, nonblocking and cancellation-cooperative.
  Python cannot force a blocking callback or one suppressing cancellation to
  stop. `asyncio.wait_for` waits for cancellation cleanup, so this is not a hard
  wall-clock guarantee. Caller cancellation propagates to in-flight children.
- This helper does not configure credentials, increase a budget or call a
  provider itself. Adapters must enforce existing authorization, request IDs,
  cost reservations, output/response byte bounds and recording rules for every
  invocation. A timeout does not prove a provider stopped or charged nothing.
  Multiple model IDs alone do not prove independent providers or judgments.
  A shared `ModelGateway` serializes calls; separate authorized gateway clients
  on the same ledger are needed for actual provider concurrency.
- The caller owns evidence correlation, freshness, privacy/disclosure consent
  for each model and round, candidate legality, all required approvals and the
  final effect. Peer ranking must not forward private rationales. Treat model
  output as untrusted; instantiate records only after bounded structured parsing.
  Agreement never replaces grants or safety checks. No live path opts in here.

Verification (from `sdk/surface-python`):

```sh
uv run --locked pytest tests/test_vote_rank.py
uv run --locked pytest
```

Tests use local async callbacks only; they demonstrate scheduling, aggregation,
validation, abstention, failure and cancellation, not live provider accuracy,
independence, latency, spend or calibration.

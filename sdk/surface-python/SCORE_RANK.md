# Exact recorded Score ranking

This opt-in offline command ranks explicit candidate IDs using caller-owned Score
criteria and exact files exported by host `Journal.replay_bytes`. It reuses
`decode_recorded_score` and `WeightedScore.aggregate`, not the normalized-input
`tools/offline/composite.py` command or the Noul composite/calibration collectors.
It neither calls a provider nor executes a candidate. This implements only the
recorded Score ranking slice of the broader typed-decisions idea.

From the repository root:

```sh
uv run --project sdk/surface-python --locked python -m coglet_surface.score_rank_cli sdk/surface-python/tests/fixtures/score_rank/manifest.json
uv run --project sdk/surface-python --locked pytest sdk/surface-python/tests/test_score_rank_cli.py sdk/surface-python/tests/test_weighted_score.py sdk/surface-python/tests/test_recorded_score.py
```

The public fixture contains synthetic decisions recorded by the real Rust host
Journal with an offline fixture Backend, not live provider data. To independently
regenerate the exact host files, choose a NEW directory (the generator refuses an
existing directory):

```sh
cargo run --locked -p coglet-llm --example score_rank_fixture -- /path/to/NEW-fixture
cmp /path/to/NEW-fixture/alpha.json sdk/surface-python/tests/fixtures/score_rank/alpha.json
cmp /path/to/NEW-fixture/beta.json sdk/surface-python/tests/fixtures/score_rank/beta.json
```

The manifest in `tests/fixtures/score_rank/manifest.json` is a complete example.
Its fields are exact; unknown or duplicate JSON fields are refused:

- `candidate_ids`: 2..255 distinct, nonempty IDs, in tie-breaking order.
- `criteria`: 1..64 objects, each with `question_id`, `levels` (2..255 ordered
  labels), positive integer `weight` (<=1,000,000), explicit `direction`
  (`higher_is_better` or `lower_is_better`) and integer confidence `threshold`
  in millionths (0..1,000,000). IDs/labels retain SDK Unicode and 1024-byte limits.
- `tie_policy`: explicit `abstain` or `first_declared`.
- `recordings`: exactly one object per candidate, with exactly one path per
  question ID. Relative paths resolve beside the manifest; absolute paths are
  accepted. A multi-question host file can be named for several questions. Each
  cell is read/validated separately, without unbounded file caching.

The host files are exact UTF-8 `Journal.replay_bytes` results, not JSON strings,
request envelopes, normalized scores, or caller-reconstructed distributions.
The CLI cannot authenticate their provenance, request correlation, freshness,
legality or grants: the caller owns that association. Files are opened read-only;
there is no output file option and inputs are never rewritten.

The fixture's alpha has quality ordinal 2 of 4 levels and cost ordinal 1 of 3
levels. With equal weights and lower-is-better cost its exact value is
`(2/3 + (1 - 1/2))/2 = 7/12`. Beta scores `1/2`. Distributions intentionally put
all mass on ordinal zero, proving that the recorded ordinal, not argmax, is used.
Confidence equals the supplied 800000 threshold and succeeds. Expected stdout:

```json
{"kind":"ranking","ranking":[{"candidate_id":"alpha","denominator":12,"numerator":7},{"candidate_id":"beta","denominator":2,"numerator":1}],"tied":["alpha"],"winner":"alpha"}
```

Values are reduced exact fractions, never rounded millionths. Ranking descends;
all ties retain declared candidate order. `tied` contains every top ID. With a
top tie, `abstain` yields a null winner and `first_declared` yields the first ID.
These are recommendations, not calibrated probabilities or execution authority.

The full batch must validate before any result is published, including a losing
candidate. Malformed host evidence produces the existing typed
`{"kind":"escalation","reason":"invalid_answer"}`; low confidence produces
`low_confidence`. SDK validation/threshold/tie precedence is unchanged. A typed
escalation exits 1, with no partial ranking. Manifest/filesystem/limit failures
exit 2 with empty stdout and the payload-free stderr `score_rank: invalid input`.
Successful rankings exit 0. Repeated runs over unchanged inputs produce identical
one-line JSON bytes (sorted object keys, ASCII escaping, final newline).

## Bounds

All inputs must be regular files; devices/FIFOs are refused without blocking.
Reads are capped even if a file grows. Before JSON allocation, the manifest is
limited to 4 MiB, depth 5, 100,000 structural/string tokens and 24,577 encoded
characters per string; integer tokens are at most 10 characters, floats and
non-finite numbers are refused. Decoded paths are <=4096 UTF-8 bytes, nonempty
and NUL-free. SDK semantic bounds apply after parsing. Before evidence reads,
candidate/criterion counts and their product are checked against existing
`MAX_CELLS = 4096`. Each cell file is <=1 MiB (`MAX_RECORD_BYTES`), with a total
16 MiB read budget including repeated references; the existing host decoder
bounds JSON structure/strings/distributions before allocation. Only decoded
answers are retained; raw file contents are not cached. Work is finite in cells,
file bytes and host decoder bounds; output is bounded by candidate IDs and exact
SDK fractions, never by raw recording payloads.

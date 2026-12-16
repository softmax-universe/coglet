# Offline retrieval-influence replay

Standalone Python 3 stdlib CLI for explicitly supplied, already-authorized exports.
It never queries a reader, provider, network, credentials, or production store.
It does not change record text, infer authorization, inject prompts, or integrate
with the shared offline CLI. IDs themselves are output, so use opaque export IDs,
not sensitive text. This ships only the recorded-ranking experiment from the
[MemCryst idea](../../docs/ideas/minimal-invoke-harness-and-memcryst-skill-coevolution.md),
not recursive invocation, skill compilation, or the full parent proposal.

## Usage and schema v1

Run from the repository root:

```sh
python3 tools/influence-replay/main.py authorized-export.jsonl --output new-result.json
python3 -m unittest discover -s tools/influence-replay -p test_replay.py -v
```

Without `--output`, success writes one compact JSON object plus newline to stdout.
A named output must be new. It is published atomically without replacing an
existing file; input paths, hardlinks and symlinks cannot be overwritten. On any
validation/replay refusal there is no success output or named-file publication;
stderr contains only `{"refusal":"CODE","version":1}` and exit status is 2.
I/O failure likewise exits 2 with `io`, without including paths or OS messages.
Output publication is not a production persistence API or crash-recovery store.
A stdout pipe can of course fail while a consumer reads it; validation finishes
before any stdout write. Parent directories must already exist.

The UTF-8 JSONL export has a required final newline, no blank lines, and no extra
fields. The first row declares the format version and the final candidate set to
rank. Subsequent rows are chronological served/feedback metadata:

```jsonl
{"version":1,"candidates":[{"id":"helpful","revision":1},{"id":"harmful","revision":1}]}
{"type":"served","episode":1,"candidates":[{"id":"helpful","revision":1},{"id":"harmful","revision":1}]}
{"type":"feedback","episode":1,"id":"helpful","revision":1,"score_permille":1000}
{"type":"feedback","episode":1,"id":"harmful","revision":1,"score_permille":-1000}
```

All integer fields require actual JSON integers (not booleans, floats or strings).
Revisions and episodes are 1 through 2^64−1. Version is exactly integer 1.
Scores are signed permille, −1000 through 1000. IDs are nonempty UTF-8, at most
128 bytes, without Unicode control characters; normalization is not performed.
Duplicate object keys, duplicate candidate IDs, unknown fields/types/versions,
NaN/Infinity, invalid UTF-8 and malformed final lines refuse the whole replay.
No text/provenance field is accepted. An empty final candidate set is valid;
a served episode must contain at least one candidate.

## State and arithmetic

Episode numbers must strictly increase on `served` (gaps are allowed). Feedback
must name an exact served episode, ID and revision. Each episode/ID can receive
one score only. A same-score repeat refuses `replay`; a different score refuses
`conflict`. Unlike the SDK's idempotent duplicate return, this export validator
intentionally rejects duplicate feedback so duplicated source rows are visible.

The last 256 served episodes are retained FIFO. Feedback at or below the eviction
watermark refuses `evicted`; later unknown episodes refuse `unknown_episode`.
Eviction keeps accumulated tallies and cannot allow an old episode number to be
reused. A newer served revision resets that ID's count and sum to zero. Older
serves/final candidates or outstanding old-revision feedback refuse
`stale_revision` (a feedback/served revision disagreement is `revision_mismatch`).
A final candidate with a newer, not-yet-scored revision receives zero weight.

For each current revision, `weight_ppm` is:

    trunc_toward_zero(sum_permille * 1000 / (count + 4))

The four zero-score pseudo-observations damp small samples. The CLI ranks only
the supplied final candidates, weight descending, then ID's raw UTF-8 bytes
ascending. It adds/drops none. Unknown revisions have zero weight. Output contains
`ranking`, a versioned diagnostic `snapshot` of revision-bound tallies and retained
episodes, and `evidence` counts of actually served episodes/applied feedback.
The snapshot is deterministic sorted-key JSON, not the Rust SDK's canonical
snapshot wire format; it is not accepted as a replay input. Replay always starts
from the explicit export, with no hidden state or snapshot import.

## Finite budgets

Fixed ceilings (no CLI override):

| Resource | Ceiling |
| --- | ---: |
| Input bytes, including newlines | 1,048,576 |
| Rows, including header | 4,096 |
| Bytes per row, excluding newline | 4,096 |
| Candidates per header/served episode | 8 |
| ID UTF-8 bytes | 128 |
| Tracked current-revision records | 2,048 |
| Retained episodes | 256 |
| Outcomes per record revision | 1,000,000 |
| Diagnostic snapshot bytes | 1,048,576 |
| Entire output bytes, including newline | 2,097,152 |
| Preflight work units | 8,000,000 |

The bounded input read and full schema validation precede replay. Work preflight
uses rows × (bounded distinct served IDs + largest 256 episode sizes + 8).
Conservative serialized snapshot/output ceilings use the largest escaped ID and
full integer widths; over-budget inputs refuse before replay, even if their
actual serialization might fit. Exact serialization limits are rechecked before
publication. Work units conservatively bound state traversal, not elapsed time.
All distinct served IDs count against the record ceiling, even if unscored and
unreferenced after eviction. Revision high-water marks are never pruned; exports
exceeding that budget refuse before replay. These constraints can refuse
otherwise structurally valid exports; callers must explicitly export less data,
not silently truncate. The per-revision outcome bound exceeds the row ceiling
and is defense-in-depth, tested with a reduced internal limit.

Typed refusal codes include `schema`, `version`, `record_type`, `json`,
`duplicate_key`, `invalid_integer`, `invalid_id`, `score_range`,
`duplicate_candidate`, `candidate_limit`, `input_bytes`, `line_bytes`,
`row_limit`, `final_newline`, `work_limit`, `snapshot_bytes`, `output_bytes`,
`record_limit`, `outcome_limit`, `episode_order`, `unknown_episode`, `evicted`,
`not_served`, `revision_mismatch`, `stale_revision`, `replay`, `conflict`,
`output_exists`, `input_alias`, and `io`. Refusals never echo input values.

## Recorded-score trial (not a causal claim)

`test_cli_50_episode_trial_and_deterministic_replay` constructs an explicitly
synthetic export: both candidates are served in each of 50 episodes; the caller
records +1000 for `beneficial` and −1000 for `harmful` each time. The real CLI
subprocess produces counts 50 per ID, sums ±50,000, and weights ±925,925; the
beneficial ID sorts first. A second subprocess gives byte-identical output, and
named-file output matches stdout byte-for-byte. Original input bytes are checked
unchanged. This demonstrates arithmetic over those actual fixture scores only:
it is not evidence of causal success, real-world task improvement, provider
behavior, or authorization. Other named tests cover negative truncation,
UTF-8 ties, eviction/anti-replay, revision resets, strict schemas, all resource
ceilings, nonzero CLI refusals, no-clobber publication and failure cleanup.

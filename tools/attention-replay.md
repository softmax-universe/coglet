# Python attention recording replay

From the repository root (no installation or dependency changes):

```sh
python3 -m tools.attention_replay tools/tests/fixtures/attention.jsonl
python3 -m tools.attention_replay - < tools/tests/fixtures/attention.jsonl
python3 -m unittest tools.tests.test_attention_replay -v
PYTHONPATH=sdk/surface-python python3 -m pytest sdk/surface-python/tests/test_attention_context.py -q
```

This offline consumer calls the public
[`Attention` API](../sdk/surface-python/coglet_surface/attention_context.py).
It does not reimplement attention, restore snapshots, schedule summarization, or
write notes to storage. This is a deterministic acceptance slice of
[the two-timescale attention idea](../docs/ideas/two-timescale-attention-context.md),
not live router integration or completion of #342. No network, provider, wall
clock, secrets, automatic prompt injection, or authority change is involved.
Text is diagnostic caller data, never submitted to a model or executed.

## JSONL input

One JSON object per LF-terminated line; the final LF is mandatory. CRLF and JSON
whitespace are accepted. Empty lines, duplicate keys at any depth, unknown or
missing fields, invalid UTF-8 (including escaped lone surrogates), floats,
non-finite numbers, arrays instead of objects and malformed/truncated JSON refuse.
No input field is implicitly defaulted. Only `provenance` permits explicit null;
null there means unknown, not verified origin. Other nulls refuse. Provenance is
an opaque caller label of 1..256 UTF-8 bytes, not evidence of persistence.

First row has exactly these fields:

```json
{"op":"configure","limits":{"recent_us":10,"recent_bytes":32,"recent_tokens":32,"recent_max":4,"notes_max":1,"note_bytes":16,"note_tokens":16},"system":{"text":"S|","tokens":2},"presence":{"text":"P|","tokens":2},"provenance":null}
```

All seven limits are required and use SDK ranges: `recent_us` 1..3600000000,
`recent_bytes` and `recent_tokens` 1..32768, `recent_max` 1..256,
`notes_max` 1..32, `note_bytes` and `note_tokens` 1..2048.
Every fragment is exactly `{"text": nonempty string, "tokens": integer}`;
text is 1..8192 UTF-8 bytes, supplied token charges are 1..8192. Charges include
any desired separators and are not tokenizer estimates. The SDK applies each
tier's tighter byte/token budget. No separators are added by replay or the SDK.

Subsequent rows contain exactly `op`, `now`, `expect` and the listed extra fields:

| op | Extra fields | Public call / result |
| --- | --- | --- |
| `event` | `fragment`, `completed` (boolean) | `event` / assigned sequence integer |
| `begin` | none | `begin` / frozen Summary |
| `complete` | `generation`, `fragment` | `complete` / Note |
| `acknowledge` | `oldest_generation`, `replacement_generation`, `persisted` (boolean) | `acknowledge` / replacement Note |
| `render` | none | `prompt` / Prompt |

`now` is caller-supplied logical microseconds in 0..18446744073709551615,
not a timestamp inferred from file order or the local machine. Generations are
integers in 1..18446744073709551615. Booleans are not integers. Numbers with
more than 20 digits refuse before conversion. The SDK permits equal clocks;
a stale clock refuses atomically, including would-be expiration.

`expect` is exactly `ok` or `refused`. This allows committed negative transition
vectors without treating unexpected failures as successful replay. A structurally
valid operation expected to refuse must raise `AttentionRefused`, and replay
checks that `state_bytes()` is unchanged. Input/schema errors always terminate
nonzero, even with `expect: refused`. An unexpected success or refusal also
terminates nonzero with no stdout. Refused operations have a labeled refusal
record with null result, never a fabricated successful result.

## Frozen summaries and persistence

`begin` captures only the completed contiguous prefix. Later events cannot enter
that frozen generation. `complete` consumes the supplied recorded note; there is
no note generator. TTL is inclusive at its exact edge; recent capacity can evict
raw events independently. Callers need a separate journal for durable raw events.

A full note tier stages a replacement. The oldest installed note stays in the
prompt; the pending note stays out until an exact acknowledgment. The Python API
binds both generations, which identify the frozen `first`/`through` ranges shown
in Note/Summary output. It has no independent ACK range arguments: invented
`first`/`through` ACK fields refuse as unknown input, not as a new protocol.
Wrong oldest or replacement generation, duplicate ACK and `persisted: false`
refuse atomically. Exact ACK removes only the oldest note, installs the pending
note, and removes only recent events in that replacement's frozen range.
Newer events survive. Notes do not expire with recent-event TTL.

`persisted: true` is exclusively a caller-recorded claim that durable persistence
of the oldest note already succeeded elsewhere. Replay neither performs nor
verifies that write and never infers success from staging, timeout, file presence,
or a missing field. Synthetic fixture ACKs are synthetic test inputs, not receipts.
Do not feed a true ACK to a live caller unless it actually verified durable success.

## Output and resource refusal

Each declared operation produces one deterministic compact JSONL record containing
`step` (1-based), `op`, `status`, `result`, `provenance`, `snapshot` and `rollover`.
Result dataclasses and metadata come from the API, not reconstructed transitions.
Snapshot is a diagnostic projection of the actual immutable `snapshot`; rollover
is the actual `rollover` or null when absent. Flight/pending nulls likewise mean
no active summary/replacement. A render result is the actual prompt text and
supplied token total. Snapshot/rollover are not persistence or import formats.
There is no invented provider latency, persistence verification, or wall-clock
metadata; those facts are unknown and not represented as measured values.

Hard limits (inclusive): 1048576 total input bytes, 65536 bytes per line including
LF, 256 rows including configuration, 8388608 output bytes including LFs. Input
reads use the remaining byte/line budget plus one sentinel byte before decoding
or JSON allocation. SDK strings and state are finite. Output uses incremental
encoding into a bounded buffer and is written only after the entire recording
validates and replays. Refusal returns exit 2, bounded stderr, and empty stdout,
including when a late line or output-size check fails. Normal success returns 0;
argparse usage errors return 2. A configuration-only recording emits no rows.

The committed synthetic fixture includes frozen generations, later arrivals,
wrong-pair and failed-persistence ACKs, exact ACK, stale clock and the exact TTL
edge. File and stdin execution must be byte-identical; no live state is sampled.

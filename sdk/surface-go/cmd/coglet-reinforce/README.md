# coglet-reinforce

Replay explicit recall reinforcement transactions from an already-authorized,
caller-owned JSONL export. This command is offline: no store access, network,
wall clock, scoring implementation, authorization inference or prompt injection.
Text is inert data. Selection is not use; only explicit `touch` transactions
reinforce records. The command calls the shipped Go SDK's
`InitializeRecallReinforcement` and `TouchRecall`.

From `sdk/surface-go`:

```sh
go build -o coglet-reinforce ./cmd/coglet-reinforce
./coglet-reinforce --input recording.jsonl
```

## Recording format

One exact JSON object per line. The first operation must be `initialize` or
`snapshot`; all later operations must be `touch`. Every field shown is required,
including zero/false/empty fields. Field names are case-sensitive; SDK record
and snapshot fields use the SDK's native exported names. Unknown fields,
duplicate fields, unknown operations, null values (except `Tags`), fractional or
negative integers, malformed Unicode, blank lines, and trailing JSON are refused.
A final newline is optional. Input must be a regular file.

Initialize an episode, a fact, and a pinned promise at explicit logical time 0:

```jsonl
{"op":"initialize","now_ms":0,"records":[{"ID":"episode","Text":"Owner reviewed the plan","Tags":["work"],"WeightPermille":1000,"Pinned":false,"Kind":"episode"},{"ID":"fact","Text":"The plan is caller-owned","Tags":[],"WeightPermille":1000,"Pinned":false,"Kind":"fact"},{"ID":"promise","Text":"Keep the commitment","Tags":null,"WeightPermille":1000,"Pinned":true,"Kind":"episode"}]}
{"op":"touch","now_ms":604800000,"ids":["episode","promise"],"forgetfulness_permille":1000}
```

Episode stability starts at one memory-day, fact stability at four, scaled by
weight. Touch IDs are explicit; unknown/duplicate IDs are errors. Forgetfulness
is explicit (0..1000000; 1000 means 1x), not a default or system setting. Pinned
stability does not grow, but use count and last-use time advance. Empty touches
are allowed and still advance the snapshot clock. Backwards time is refused,
even for an empty touch or an untouched row.

Success writes exactly one final SDK snapshot JSON object to stdout, retaining
`ClockMS`, record order, and all record metadata. It writes nothing until the
entire recording validates and replays. Failure exits nonzero with a generic
stderr diagnostic (never echoing caller data) and no success output for invalid
input. Input is never modified. As with any stdout tool, an output-device error
may leave externally written bytes; check the exit status, and use a temporary
file plus rename if durable atomic file replacement is needed.

To resume, wrap the entire previous output as the value of `snapshot` on the
first line, then append touches. For example, this empty snapshot retains a
clock even though it has no rows:

```jsonl
{"op":"snapshot","snapshot":{"ClockMS":604800000,"Records":[]}}
{"op":"touch","now_ms":1209600000,"ids":[],"forgetfulness_permille":1000}
```

Do not reconstruct the clock from row timestamps. The SDK validates the full
snapshot, including untouched rows, before accepting it. `snapshot` is a resume
operation, not a reset permitted midway through a recording. No command result
confers access rights or causes memory to enter a prompt.

## Resource limits and verification

Limits are refusals, not truncation: 16 MiB per input file (also enforced while
reading), 8 MiB per JSONL line excluding the newline, 1024 operations, 2048
records or touch IDs, eight tags per record, 128-byte IDs/tags, and 2048-byte
record text. Array counts are checked before allocating typed slices; bounded
UTF-8 source strings are tokenized before typed decoding. Snapshot output size
is bounded from the SDK's validated row/string limits. A recording or resume
line must fit the line cap even when individual fields fit their SDK limits.

```sh
go test ./...
go test ./cmd/coglet-reinforce
```

`TestMain` builds the actual command. Named compiled-command integration tests:

- `TestCompiledInitializeEpisodeFactStability`: native SDK parity and byte-stable replay.
- `TestCompiledWeeklyReinforcementPinnedAndResume`: eight weekly touches, pinned and untouched rows, full metadata and explicit-clock resume parity.
- `TestCompiledAtomicBackwardsUnknownAndDuplicateRefusal`: late failures produce no partial success.
- `TestCompiledMalformedSnapshotsRefused`: invalid untouched rows, times, stability, kinds and IDs.
- `TestCompiledStrictJSONRefusals`: exact schema, types, Unicode and framing.
- `TestCompiledByteCountAndArrayBounds`: byte, operation and collection caps.
- `TestCompiledUsageRefusals`: invalid command invocations.

This is only the explicit reinforcement replay slice of the broader memory
recall idea; it does not implement ranking, sweeping, reader visibility,
embeddings or unbidden recall.

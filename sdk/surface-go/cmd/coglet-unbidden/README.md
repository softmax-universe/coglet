# coglet-unbidden

Offline inspection of explicit unbidden-recall previews and accept/reject
choices using the shipped Go SDK's `UnbiddenRecall` and preview `Commit`.
No network, clock, memory-store access, inferred authorization, or automatic
prompt insertion. Inputs must be synthetic or already authorized by the caller.
Returned record text is literal data, not an instruction or a rendered prompt.
Accept means the caller explicitly chose that record for its own context; the
command only records the SDK cooldown state, not a context insertion.

From `sdk/surface-go`:

```sh
go build -o coglet-unbidden ./cmd/coglet-unbidden
./coglet-unbidden --input recording.jsonl
go test ./...
go test ./cmd/coglet-unbidden
```

## Recording format

One exact-key JSON object per line. All listed fields are required, including
empty tags. Numbers are unsigned decimal integers, not fractions or exponents.
No defaults or field aliases. Begin with exactly one `snapshot`, followed by
zero or more `cooldown` and `record` rows, then decisions. Snapshot rows cannot
appear after decisions begin; a recording with no decisions is validated too.

```jsonl
{"op":"snapshot","revision":0,"last_committed_ms":0}
{"op":"record","id":"door","text":"red door","tags":[],"weight_permille":1000,"pinned":true,"last_used_ms":0,"stability_ms":1}
{"op":"preview","name":"first","text":"red door","tags":[],"seed":7,"limit":1,"forgetfulness_permille":1000,"now_ms":10,"cooldown_ms":100}
{"op":"reject","name":"first"}
{"op":"preview","name":"second","text":"red door","tags":[],"seed":7,"limit":1,"forgetfulness_permille":1000,"now_ms":1,"cooldown_ms":100}
{"op":"accept","name":"second"}
```

The rejected preview at time 10 does not advance time: acceptance at time 1 is
valid. A successful accept increments revision and sets last committed time.
Cooldown is per record; its exact deadline is eligible. Suppressed higher
matches do not hide eligible lower matches. `limit` is 0 (disabled, but still
validates every input) or 1. All scoring, seeded forgetting, input validation,
ordering and cooldown behavior come from the SDK, not a second implementation.
See [SDK implementation](../../unbidden_recall.go) and
[recall input bounds](../../recall_selection.go).

A restored snapshot may include entries such as:

```jsonl
{"op":"snapshot","revision":1,"last_committed_ms":1}
{"op":"cooldown","id":"door","until_ms":101}
```

Revision zero must have no entries and last committed time zero. Each cooldown
ID must be unique and its deadline greater than last committed time. Preserve
revision and time even if cooldown entries have expired. The SDK validates the
entire restored state; this is not an authenticity or authorization check.

Each `preview` name is a unique nonempty string of at most 128 UTF-8 bytes for
this recording. A positive preview is retained in-process until `accept` or
`reject`. Either decision consumes its name. A disabled/no-match preview has
no pending proposal and cannot be accepted or rejected. Reusing any preview
name is refused. Several previews may coexist, but accepting one makes others
based on the old state stale; attempting to accept a stale preview refuses the
whole recording, not a successful prefix. Rejection discards only that proposal
and changes neither state nor time. Unresolved proposals at EOF are discarded.

## Output and refusal

Stdout is JSONL: one row for each decision, then a `final` row. Each row has
`op`, `name`, `hit` and `state`. `hit` is a single SDK `RecallHit` only on a
positive preview, otherwise null. State uses the SDK's exact exported fields
`Revision`, `LastCommittedMS`, and `Entries` (`ID`, `UntilMS`); record hits use
`ID`, `Text`, `Score`, `ChancePPM`. Entries may be null when empty. The final
row has an empty name and null hit. These are explicit state snapshots, not
permissions or prompts. To replay a snapshot, map its exported fields into the
`snapshot` and `cooldown` input rows above; pending previews are never persisted.

All input is validated and all results buffered before stdout is written.
Malformed snapshots, unknown fields/ops, duplicate keys, null, nested objects,
trailing JSON, invalid UTF-8 or unpaired UTF-16 escapes, SDK validation failures,
and exceeded bounds exit nonzero with no stdout, including after valid decisions.
Stderr contains only a generic error, never input text. Output write failures
also exit nonzero (an OS-level failed write cannot retract bytes already written).
The command never rewrites the input or persists state elsewhere.

Local resource limits (not permissions):

- Regular input file only, at most 8 MiB, including a read-time growth bound.
- At most 32 KiB per line, checked with a fixed-size scanner buffer before decode.
- At most 2048 record rows and 2048 cooldown rows; check before append.
- At most 128 decisions and 64 simultaneously pending positive previews.
- At most 8 tags, each at most 128 bytes; check before array append.
- At most 4 MiB buffered output. A single encoded row is bounded in advance by
  2048 cooldown entries (128-byte IDs), one 2048-byte hit and fixed metadata;
  JSON escaping is at most 6x. The capped writer bounds cumulative buffering.
- SDK bounds additionally cover IDs, text, weights, tags, timestamps, revision
  and arithmetic overflow. No excess input is silently truncated.

## Compiled-command acceptance tests

`main_test.go` builds the real executable once and invokes it with file inputs:

- `TestCompiledPreviewRejectDoesNotAdvanceTime`
- `TestCompiledStalePreviewRefusedAtomically`
- `TestCompiledExactCooldownBoundaryAndLowerMatch`
- `TestCompiledDisabledValidatesAllRecordsAndState`
- `TestCompiledDeterministicReplayAndSDKParity`
- `TestCompiledMalformedInputNeverEmitsPartialSuccess`
- `TestCompiledResourceBounds`
- `TestCompiledLiteralTextAndNoImplicitCommit`
- `TestCompiledArgumentsRefused`

The broader memory recall proposal (#382) remains open; this command is only an
offline inspection tool for the existing SDK selector and explicit decisions.

# Offline Swift last-seen replay

A finite, caller-owned observation consumer for the shipped Swift
`CogletSurface.LastSeenTable` API. It imports the local package at
`../../sdk/surface-swift`; it does not modify or reimplement that table.
This is one offline acceptance slice of idea #382, not full memory integration.
It makes no cross-language parity claim.

## Run

Requires Swift 6.0 or later (Linux or macOS 14+). From the repository root:

```sh
swift test --package-path tools/last-seen-swift
swift run --package-path tools/last-seen-swift LastSeenReplay tools/last-seen-swift/fixtures/small.jsonl
python3 scripts/check_structure.py
```

Only one filename argument is accepted. No network, wall clock, provider,
inference, live state, implicit membership/disappearance, or authorization
changes are involved. The committed fixture is synthetic, not product data.
No file is rewritten. Do not use the output as an authorization decision.

## Frozen recording format and bounds

Input is nonempty UTF-8 JSONL. Every observation, including the last, must end
with LF; CRLF is accepted. A missing final LF is a truncated recording, even if
its last object otherwise parses. Blank lines, BOMs, comments, trailing content,
invalid UTF-8, invalid escapes and unpaired UTF-16 surrogate escapes are refused.
JSON whitespace (space, tab, CR) is allowed around tokens within a line.

Each line has exactly these four fields, in any order, once each:

```json
{"reader":"reader-a","thing":"lamp","state":"on","sequence":0}
```

- `reader`: nonempty string, at most 128 decoded UTF-8 bytes.
- `thing`: nonempty string, at most 128 decoded UTF-8 bytes; passed directly as
  the SDK's `entity` argument.
- `state`: required string of 0–2048 decoded UTF-8 bytes, or explicit JSON `null`
  for disappearance. Missing state is not absence. Empty string is present.
- `sequence`: unsigned decimal JSON integer, 0–18446744073709551615 inclusive.
  No sign, leading zero (except zero itself), fraction, exponent, quoted number,
  Boolean, null, or floating-point conversion is accepted.

Unknown and duplicate fields (including escaped spellings of the same key),
wrong types and nested values are refused. Strings retain exact UTF-8 matching,
without normalization, case folding or trimming.

All limits are inclusive and fixed, not configurable:

| Resource | Cap |
| --- | --- |
| Complete input, including newlines | 1,048,576 bytes |
| One line, excluding LF but including CR | 16,384 bytes |
| Observation records | 8,192 |
| Retained `(reader, thing)` rows, across all readers | 4,096 (SDK cap) |
| Complete stdout report, including final LF | 1,048,576 bytes |

Input reads request no more than the remaining byte budget plus one sentinel
byte; the program does not map or load an arbitrarily large file. Parsing is
nonrecursive and holds at most one bounded line. SDK row allocation is capped;
changes are encoded one at a time into the bounded output buffer. Each small
JSON encoding allocation is bounded by SDK ID/state caps; appending refuses
before exceeding the output budget. Input and output caps are independent:
a valid recording may still be refused because its report would be too large.

## Exact Swift semantics and output

There is one fresh table per invocation, with one global strictly increasing
logical `sequence`, not a timestamp and not a per-reader counter. The first
sequence may be zero; every accepted observation advances the watermark,
including unchanged state and unknown absence. Equal or stale sequences cause
the entire replay to fail, also across readers and after disappearance.
`UInt64.max` is valid as a terminal observation; no sequence wraps.

First presence is a silent baseline. Unchanged state is silent. A changed state
emits one actual SDK change and replaces the baseline. Explicit disappearance
emits once and frees the row. Unknown/repeated absence is silent. Reappearance
establishes a fresh silent baseline. Other readers' rows are independent.
Omitting a thing from later lines never implies disappearance.

On success stdout is one compact JSON object plus LF. `changes` follows
observation order and contains the actual SDK diffs (`reader`, `thing`, `was`,
`now`, `sequence`), with disappearance encoded as `"now":null`.
`entries` is the final SDK snapshot ordered by reader UTF-8 bytes, then thing
UTF-8 bytes, with `reader`, `thing`, `state`. `lastSequence` is the final SDK
watermark. Object keys are deterministic; repeated invocations on the same
recording with the same Swift toolchain produce byte-identical output.

Malformed/truncated input, a bound violation, stale sequence or I/O failure
returns nonzero with a fixed diagnostic on stderr. No caller values are echoed.
All validation and report construction finish before any stdout write, so input
refusal never publishes a success-shaped prefix. An OS failure during the final
stdout write can still leave a partial write; consumers must check exit status.

## Executable acceptance

`CommandTests` launches the actual executable, not a parallel state model:

- `testOnceOnlyAndReappearanceAndReaderIsolation`: baseline, unchanged, change
  once, disappearance once, reappearance, reader isolation, byte repeatability.
- `testSilentBaselineEmptyAndUnknownAbsence`: empty present state and absence.
- `testGlobalEqualAndStaleSequenceIncludingAbsence`: global watermark and max.
- `testUTF8ByteBoundariesAndExactMatching`: byte caps and unnormalized IDs.
- `testRowsInclusiveCapacityAndDisappearanceFreesRow`: row cap and release.
- `testFileLineRecordAndOutputCaps`: inclusive input/line/record caps and output
  refusal, with empty stdout on failure.
- `testMalformedAndTruncatedRecordingsNeverPublish`: strict shape/types/ranges,
  malformed suffixes, missing LF, UTF-8, escape and duplicate-field refusals.
- `testEscapesCRLFAndKeyOrder`: legal escape decoding, CRLF and reordered keys.

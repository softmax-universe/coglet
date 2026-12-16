# Caller-owned narrator diary

`NarratorDiary` is an opt-in local value utility. Supply completed-run facts explicitly;
no transcript is acquired, no provider/LLM is called, no file is read or written, and no
context is changed automatically. `RunCompaction` remains a separate metadata-only API.
This is the narrator/frozen-range portion of idea #328, not the full idea.

```swift
import CogletSurface

var diary = NarratorDiary()
try diary.recordRun(.init(runID: "build-1", coglet: "builder", outcome: .completed,
                         atMS: 42, facts: ["opened PR 12", "waited on CI"]))
let selected = diary.injectRecent(10) // explicit local selection, not a model call
// selected.text: "- [#0 t=42] I finished run build-1 in builder: opened PR 12; waited on CI.\n"
let frozen = selected.injection.encode() // caller decides whether/where to retain bytes
let snapshot = diary.encode()
try diary.recordRun(.init(runID: "build-2", coglet: "builder", outcome: .failed,
                         atMS: 43, facts: []))
let boundary = try NarratorDiary.Injection.parse(frozen)
let replayed = try diary.replay(boundary)
assert(replayed == selected.text) // ignores the later append
let restored = try NarratorDiary.parse(snapshot)
assert(restored.encode() == snapshot)
```

## Limits and failures

All times and range indices are `UInt64` (including the full `UInt64.max` time).
Times may be equal but cannot regress. Each diary holds at most 4096 entries with
byte-distinct run IDs. IDs and coglet names are nonempty, at most 128 UTF-8 bytes,
and exclude Unicode Cc controls (U+0000–001F and U+007F–009F). Each completion has at
most 16 nonempty, control-free facts, each at most 256 UTF-8 bytes; the narrated
entry is at most 2048 UTF-8 bytes. Limits are bytes, not Swift grapheme counts.
Unicode is never normalized: `é` and `e` + combining acute are distinct run IDs.

`recordRun` validates before mutation and throws `NarratorDiary.Error`; failures
leave the entire value unchanged. Parsing constructs a new value: assign it only
on success. No truncation, eviction, partial import, or overwrite occurs. Parsed
entry text is stored text, not re-narrated or interpreted as authoritative facts;
as in Rust, parsing checks its nonempty/2048-byte bound, identifiers, unique IDs,
time order, indices, and chain, but cannot recover the original facts/outcome.

`recent(n)` returns newest entries oldest-first, clamped to 50 (negative selects
none). `injectRecent(n)` returns that text plus a frozen range naming the first
index, count, final chain digest and exact text digest. Empty selection uses
`first=0`, `count=0`, empty head digest. `replay` refuses unavailable ranges or
modified digests rather than consulting the live tail. Boundaries are plain local
values, not runtime trace events, step order, context authority or prompt wiring.

## Canonical bytes and compatibility

Diary JSONL is one LF-terminated entry per line (empty diary is empty bytes), in
field order `index,run_id,coglet,at_ms,text,digest`, with no extra whitespace or
unknown/duplicate fields. Numbers are unsigned decimal integer tokens without
leading zeros; no floats, exponents, booleans, or lossy Foundation number conversion.
Strings use Rust `serde_json` spelling, leave UTF-8 and `/` literal, escape quote,
backslash and C0 controls. Noncanonical equivalent JSON is refused. JSONL input
is bounded to 4096 × 16384 bytes, with a 16384-byte per-line bound checked before
decoding. This conservative bound covers every valid entry, including escaped
stored text. Boundaries use canonical JSON (not JSONL), at most 256 input bytes,
with field order `first,count,head_digest,text_digest`; range validation also
applies to caller-constructed values. Keep encoded boundaries within those limits.

The chain is Rust-compatible, length-prefixed FNV-1a-64: for each part hash its
8-byte little-endian byte length then its bytes, using offset `cbf29ce484222325`
and wrapping prime `100000001b3`. Entry parts are previous lowercase hex digest
(empty initially), little-endian index, run ID, coglet, little-endian time, and
narrated text. Text digests hash one part: the complete rendered selection.
These public, unkeyed digests detect accidental drift ONLY. A rewriter can recompute
them. They authenticate neither a producer nor an action and confer no grants.

`NarratorDiaryTests.testRustVectors`, `testAtomicRefusals`, `testBoundsAndSelection`
and `testFrozenReplay` pin independent Rust bytes, UTF-8 and integer boundaries,
mutation refusal and frozen replay. Run:

```sh
swift test --package-path sdk/surface-swift --filter NarratorDiaryTests
swift test --package-path sdk/surface-swift
```

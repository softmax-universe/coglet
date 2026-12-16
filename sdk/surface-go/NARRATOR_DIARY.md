# Caller-owned narrator diary

`NarratorDiary` is an opt-in, in-memory utility for explicit run completion facts.
It performs no IO, transcript acquisition, model calls, persistence, scheduling,
authority checks or automatic context integration. It is separate from the
metadata-only run compaction utility. No wire/ABI or runtime wiring changes.

```go
var diary surface.NarratorDiary // zero value is ready
entry, err := diary.RecordRun(surface.NarratorRunCompletion{
    RunID: "r1", Coglet: "builder", Outcome: surface.NarratorCompleted,
    AtMS: 5, Facts: []string{"opened a PR", "waited on CI"},
})
if err != nil { return err }
_ = entry // value snapshot
boundary, text := diary.InjectRecent(3) // explicit selection, not injection into a model
_ = text // caller decides whether/how to use context-only text
frozen, err := boundary.Encode() // canonical single-boundary JSONL
if err != nil { return err }
// Store frozen and diary.Encode() yourself, if desired. No file is opened here.
restored, err := surface.ParseNarratorDiaryInjection(frozen)
if err != nil { return err }
replayed, err := restored.Replay(&diary)
if err != nil { return err }
_ = replayed // identical even after later appends
```

Import the module `github.com/softmax-universe/coglet/sdk/surface-go` (package
`surface`). See the executable `ExampleNarratorDiary` for a complete local example.
`NarrateRun` is also usable without a diary. Outcomes render as “I finished run”,
“I failed in run”, or “I was cancelled during run”. Ordered facts are joined with
`; `, no facts renders `nothing notable`, and a final period is always added.
Facts are caller claims, not verified execution or instructions to be obeyed.

## Bounds and atomic refusal

All string limits count UTF-8 bytes: IDs 128, each fact 256, rendered text 2048;
at most 16 facts and 4096 entries. IDs/facts must be nonempty valid UTF-8 without
Unicode control characters. Times are unsigned 64-bit caller-supplied logical
milliseconds, including 0 and 18446744073709551615; they cannot regress, but may
repeat. Run IDs cannot repeat. Unknown outcomes refuse. Invalid/oversized inputs
return an error before mutation; no partial entry, parsed diary or replay text is
returned. Errors are exported sentinel values usable with `errors.Is`.

`Entries` and `Recent` return detached value snapshots. `Recent(n)` and
`InjectRecent(n)` select the newest entries oldest-first, clamping to 50;
nonpositive n selects none. The diary is append-only, not an evicting ring.
At capacity the caller must deliberately start a different diary. Concurrent
access (including reads) must be serialized by the caller.

## Deterministic bytes and frozen replay

`Encode` emits one canonical LF-terminated JSON object per entry, with fields
`index,run_id,coglet,at_ms,text,digest` in that order; an empty diary emits no
bytes. `ParseNarratorDiary` accepts exactly those canonical bytes and verifies
indices, chain, bounds, duplicate IDs and time order. JSON numbers retain all
uint64 bits. Alternate escaping, whitespace, field order, unknown/duplicate keys,
missing fields, blank lines, and a missing final LF refuse. Strings match Rust
`serde_json` (including raw UTF-8, `<>&` and U+2028/U+2029, not Go HTML escaping).
Parsing permits bounded arbitrary entry text as in Rust, not only text produced
by this narrator; it cannot establish the origin or truth of imported entries.

Digests match Rust `sdk/memory::diary`: FNV-1a-64, lowercase 16-digit hex, each
part prefixed by its byte length as little-endian u64. Entry parts are previous
digest, little-endian index, run ID, coglet, little-endian time and text. Text
checksums frame one part containing the entire selected plain text:
`- [#INDEX t=TIME] TEXT\n` per entry. These are accidental-drift checks, NOT
cryptographic authentication, grants, identity, safety or provenance proofs.
A malicious rewriter can recompute them.

An explicit `NarratorDiaryInjection` names `first,count,head_digest,text_digest`.
Its `Encode`/`ParseNarratorDiaryInjection` freeze exactly one canonical JSONL
boundary, compatible with the Rust injection object (plus LF), not a Rust Trace
record. `Replay` uses only that frozen range, never the current recent tail;
missing ranges or changed head/text digests refuse. Empty selection has first=0,
count=0 and an empty head digest, and stays empty after appends. Boundary parsers
bound ranges to the diary capacity and count to 50. No event/trace recorder,
step clock or compaction/prompt builder is introduced by this utility.

Acceptance: `TestNarratorDiaryRustVectors`, `TestNarratorDiaryAtomicRefusals`,
`TestNarratorDiaryBounds`, `TestNarratorDiaryFrozenReplay`, and
`ExampleNarratorDiary`. Rust vectors are frozen independently from main
f6463fffea7201cf6e7c69a96d833c4956efde3c, including UTF-8, HTML characters,
U+2028, 2^53+1 and u64::MAX; Go does not regenerate expectations at test time.

Run locally:

```sh
go test ./... -run TestNarratorDiary -count=1
go test ./...
```

This implements only the local narrator/recorded-range portion of idea #328.
It does not complete the idea's narrator coglet, Hub diary, reflection loop,
transcript-governed compaction or automatic session context integration.

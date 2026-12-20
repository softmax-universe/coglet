# Recorded think hygiene replay (Swift)

An offline, advisory report over an explicit caller-exported recording. Calls the
shipped `CogletSurface.ThinkHygiene` API; it does not execute tools or attach to a
Session, dispatch, provider, clock, network, secret store, or discovery service.
No automatic prompt insertion or new authorization/policy authority is added.
This is a bounded slice of [ARC programs](../../docs/ideas/arc-plan-programs.md),
not runtime integration or completion of that broader idea.

```sh
swift test --package-path tools/think-hygiene-swift
swift run --package-path tools/think-hygiene-swift think-hygiene-replay \
  < tools/think-hygiene-swift/Fixtures/recorded.json
```

The executable takes no arguments and reads one UTF-8 JSON document from stdin.
The committed fixture is synthetic. `provenance: "caller-export"` is a required
caller assertion, not authenticated provenance: the caller owns the recording,
work-unit accounting, recall results, accumulated replies and think boundaries.
Do not feed secrets. The command cannot prove that recorded calls really ran or
that resets represent genuinely new thinks.

## Input

The root has exactly `provenance` and `operations`. Operations are ordered; the
first must be `newThink`. Every operation has exactly the fields shown:

| Operation | Fields besides `op` | Meaning |
| --- | --- | --- |
| `newThink` | `id`, `workLimit` | Explicit new SDK value; unique ID, 1–64 ASCII letters/digits/underscore/hyphen |
| `thinking` | `units` | Charge deterministic caller-supplied work, including repair work |
| `tool` | `tool`, `arguments` | Ask SDK admission only; arguments are integer-only JSON |
| `recall` | `results` | Caller-supplied JSON array; empty is explicitly `foundNothing` |
| `reply` | `accumulated` | Entire accumulated reply, not a chunk; SDK repetition stop latches |

`workLimit` and `units` must be unsigned integer literals in 0...UInt64.max.
Arguments/results support null, booleans, strings, arrays, objects and integer
literals in Int64.min...UInt64.max. Fractions, exponents, leading zeros, `-0`,
coercions and out-of-range literals are rejected. Object keys are compared as
decoded UTF-8 bytes (escaped duplicates are invalid); Unicode normalization is
not performed. Duplicate think IDs are invalid even after stop. No implicit
reset occurs on a refusal, repair, reply or recall. A distinct `newThink` is the
only reset, including after a terminal stop.

## Bounds and failure contract

The wrapper accepts at most 1,048,576 input bytes inclusive (including whitespace),
1,024 operations, 1,024 members per object/array, 65,536 value nodes, nesting depth
20 (root depth zero; keys are not nodes), and 8,192 decoded UTF-8 bytes per string.
These bounds limit parsing, not SDK policy. Argument depth 16 is document depth
19; the SDK's smaller call/reply/history/node limits are unchanged. All traversal,
allocation and output are bounded by these limits. At most 1,025 fixed-schema
metadata rows are emitted; payloads and caller IDs/tool names are never echoed.

Invalid UTF-8, malformed/truncated JSON, trailing records, unknown/missing fields,
duplicate keys/IDs, wrong types/ranges or wrapper-limit violations reject the
whole recording with nonzero exit, empty stdout and a fixed stderr message.
Input is never modified. No partial report is published, including when a late
operation is invalid. Valid recordings with SDK refusals still exit zero: those
refusals are the requested report, not malformed input.

## Output and scope

Sorted-key JSONL rows contain `index` (zero-based operation), `decision`,
`usedWork`, `callCount` and `stopped`. A final row has index equal to the operation
count and decision `final`, exposing the terminal state without payloads. Output
is byte-identical for repeated execution of the same recording.

Decisions are `newThink`, `admitted`, `found`, `foundNothing`, `proceed`, `stop`, or
`refused:duplicateTool|limit|invalidCall|budget|stopped`. All charging,
canonicalized duplicate detection and repetition decisions come from the SDK.
Refusals leave SDK state unchanged. A latched stop refuses every subsequent
non-reset operation, even a zero-work charge or different tool. A reset begins a
separate caller-asserted think; it must never be used to retry a refused operation
in the same real think. Admission here is advisory and never permission to run a
tool or release a reply. Callers remain responsible for real execution grants,
withholding/cancelling output on stop, and keeping one authoritative SDK value.

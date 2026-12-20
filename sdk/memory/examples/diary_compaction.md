# Offline run-aligned compaction artifacts

This Cargo example consumes caller-exported recordings, not a live session. It
uses the existing `coglet_memory::diary` planner and Trace without changing their
contracts. It exports the exact summarizer input; it never calls a model,
generates a summary, reflects goals/preferences/lessons, or changes a diary.

From the repository root:

```sh
cargo run --locked -p coglet-memory --example diary_compaction -- sdk/memory/tests/fixtures/diary_compaction.json
cargo test --locked -p coglet-memory --test diary_compaction_cli
```

## Input

Pass exactly one local JSON file path. Input may be pretty-printed; output is one
compact JSON object followed by LF, with stable struct-field order. All fields
are required. Unknown fields, duplicate struct fields, trailing JSON, invalid
UTF-8, or malformed recordings fail with nonzero status, diagnostic stderr and
empty stdout. The entire artifact is validated and serialized before writing;
an OS error while writing stdout cannot be made transactional.

A plan request has these fields (see the executable fixture):

- `mode`: `"plan"`.
- `diary_snapshot`: the exact canonical JSONL string from `Diary::encode()`.
  Empty string is a valid empty diary. JSONL lines must retain their LF endings,
  field order and hash chain. Arbitrary JSON arrays are not snapshots.
- `own`: the coglet whose transcript this is; nonempty, at most 128 UTF-8 bytes,
  no control characters.
- `step`: caller-supplied u64 logical step for the frozen compaction boundary.
- `transcript`: ordered batches `{run_id, seq, cost, text}`. Runs must be
  contiguous; a run cannot reappear. IDs follow the same bound as `own`. Sequence
  numbers are u64 and must strictly increase inside each run; gaps and arbitrary
  starting numbers are allowed. Cost is caller-recorded u32, not a tokenizer or
  measured provider usage. Text is verbatim UTF-8 and may include newlines.
- `policy`: `{runs_kept, budget, diary_lines}`. `runs_kept` is 1..8192;
  `budget` is u64 in the same caller-defined units as cost; `diary_lines` is
  0..50. Unlike the library's clamping API this consumer rejects out-of-range
  policy counts rather than silently truncating them.

The planner retains up to `runs_kept` newest whole runs within budget. It always
retains the newest run whole even if that run alone exceeds budget. No event
batch is split; no inference about completion or in-flight state is made beyond
protecting that newest run.

## Artifact

`version` is 1. `cut` and `summarized_batches` name the exclusive transcript
prefix `[0, cut)` to summarize. `summarized_runs` lists those run IDs in order.
`retained_tail` is the exact `[cut, ..)` batch slice, including sequence, cost
and text; `retained_runs` and `retained_cost` describe that whole-run tail.
`summarizer_prompt` is byte-for-byte `plan_compaction` output, containing the
transcript precedence rule, bounded diary context with own-run authority tags,
and only the transcript prefix to summarize. Recordings are data, not trusted
instructions: rendering this prompt does not authorize a future provider call.

`frozen_trace` is canonical existing `Trace::freeze()` JSONL with exactly one
`compaction` record, naming `step`, `cut`, and the exact diary range, head digest
and text digest. Empty/single-run history, or a budget large enough to keep all
runs, is an explicit successful no-op: `cut: 0`, null prompt, full retained tail,
and empty trace. There is never a generated summary field.

## Replay

To verify a saved artifact, copy the original request, set `mode` to `"replay"`,
and add `artifact` containing the parsed output object. Supply the same transcript,
own coglet, step and policy, plus either the original diary snapshot or a valid
append-only extension of it. This is a second ordinary invocation of the same
example; replay emits the same canonical artifact, not a success-only wrapper.

Replay parses and verifies the entire supplied diary chain, thaws the canonical
Trace, and calls its range/digest replay verifier. It replans against the diary
prefix ending at the recorded range, not the current newest entries. It compares
the complete expected artifact (including prompt, cut, metadata, tail and frozen
trace) before emitting anything. It rejects missing/changed frozen entries,
interleaving, altered output and incompatible transcript/policy boundaries.
Later entries never leak into a frozen prompt. With zero diary lines there is
no diary context to bind; a no-op has no injection boundary at all.

The Trace's FNV digests detect accidental drift, not authentication. This is not
a signature or a claim that caller recordings are truthful. Replay verifies the
artifact's derivation and exact boundaries, not an original input envelope:
changes irrelevant to the output (e.g. a summarized batch cost that leaves the
same cut) are not distinguishable. Keep the original caller recordings if exact
input-envelope provenance is needed. No wire/security format is introduced.

## Resource bounds

The file reader stops after 32 MiB + 1 byte and refuses oversized input. After
parsing, diary JSONL is at most 16 MiB, with the SDK's 4096-entry, 2048-byte entry
and identifier bounds and append invariants. The transcript has at most 8192
batches, each text at most 64 KiB and total text at most 4 MiB. Output is at most
32 MiB, checked before stdout. All byte bounds count UTF-8 bytes, not characters.
JSON escaping counts toward input/output envelope bounds. Full-envelope parsing
and replay artifact allocations are bounded by the file limit. There are no
network, provider, clock, random, action or output-file side effects.

The integration tests launch the real example executable. They cover whole-run
over-budget retention, exact transcript-precedence rendering, frozen replay
after growth, interleaved/tampered refusal, artifact/transcript mismatches,
no-ops, policy boundaries, byte/count limits and empty-stdout errors. Tests use
a disposable caller-private Cargo target via `CARGO_TARGET_DIR`; clean that
target after verification. The fixture and tests are offline proof only, not
qualification of live narrator scheduling or a model summarizer.

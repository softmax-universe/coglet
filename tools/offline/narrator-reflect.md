# Recorded narrator reflection consumer

`narrator-reflect` consumes a structured result that has already been recorded.
It does not extract facts, run a model, schedule reflection, contact a provider,
write a diary, or promote anything to authoritative memory. This implements only
an offline consumer slice of [idea #328](../../docs/ideas/narrator-diary-and-run-aligned-compaction.md),
not that entire idea or a live slow-reflection loop.

Run from the repository root, with only exports you are authorized to read:

```sh
python3 -B -m tools.offline narrator-reflect \
  --diary diary.jsonl --result recorded.json --state prior-state.json \
  --planning planning.json --scope private-cogent --first 0 --count 1 \
  --recent-count 50 > new-envelope.json
```

Required invariant: keep all inputs unchanged. The tool opens inputs read-only
and writes one fully validated JSON envelope to stdout, never opening an output
file. The shell can truncate a redirected file before the tool runs: never
redirect onto any input, alias, symlink or hardlink to an input. Keep the envelope
private; it contains diary and reflection content and is not a disclosure grant.
Check exit status before retaining it. Failure returns 2, a fixed diagnostic on
stderr and no state or planning input on stdout. Files must be regular, not
FIFOs/devices. There is no directory discovery, database or ambient memory read.

## Explicit inputs

All JSON rejects duplicate keys, noninteger numbers and invalid UTF-8. Schemas
below are closed: required keys must be present and unknown keys are refused.
The diary is JSONL of the existing `sdk/memory/src/diary.rs` Entry shape:

```json
{"index":0,"run_id":"run-0","coglet":"speaker","at_ms":0,"text":"I noted the user prefers quiet mornings.","digest":"2a132897548a671e"}
```

The example digest is illustrative; use the digest from your actual export.
The consumer validates consecutive zero-based indices, unique run IDs,
nondecreasing u64 logical time and the full existing FNV-1a chain. It accepts
insignificant JSON whitespace/key order (unlike Rust's canonical byte parser),
but does not repair or rewrite the export. Every line must end in LF.

Each recorded result carries an explicit local privacy scope and a unique
`reflection_id` within that scope:

```json
{
  "version": 1,
  "scope": "private-cogent",
  "reflection_id": "recorded-1",
  "range": {
    "first": 0, "count": 1,
    "head_digest": "FROM_LAST_SELECTED_ENTRY",
    "text_digest": "FROM_EXACT_SELECTED_TEXT"
  },
  "goals": [],
  "preferences": [{"text": "Prefer quiet mornings.", "source_entry_ids": [0]}],
  "lessons": []
}
```

The range must exactly match `--first` and `--count`; count must be positive.
`head_digest` is the last selected Entry's digest, not today's diary head.
`text_digest` follows the existing DiaryInjection algorithm: concatenate
`- [#INDEX t=AT_MS] TEXT\n` for the selected range and FNV hash that UTF-8
text as one length-prefixed part. Each FNV part has its byte length encoded as
little-endian u64 followed by the bytes; use the existing offset basis
14695981039346656037 and wrapping multiplier 1099511628211. Entry hashing uses
previous digest UTF-8, index LE-u64, run ID UTF-8, coglet UTF-8, time LE-u64,
text UTF-8, each length-prefixed separately. These checks detect drift, not
forgery, truth or source authorization. IDs in `source_entry_ids` are Entry
indices; they must be unique and inside this exact frozen range, not merely
somewhere in the diary. No semantic truth checking is claimed.

Prior state, including the initially empty state, is explicit and caller-owned:

```json
{"version":1,"scope":"private-cogent","reflections":[]}
```

The output state's `reflections` contains the full original recorded results in
insertion order. Every prior record is revalidated against the supplied diary,
not trusted because it appeared in state. Identical identity/result replay is
idempotent (object key order does not matter); changed content under an existing
identity, duplicate identities in prior state, scope mismatch, unknown source
entries or changed range digests are errors. New identities append, never
replace or coalesce claims. Contradictory claims with different identities remain
fallible recorded context; the consumer does not decide which is true.

Retain the full append-only snapshot needed to validate prior ranges. Later
diary growth may change recent context but cannot change a retained reflection,
its range or its sources. A truncated/rebased/replaced diary is not a substitute
snapshot. The scope string is a caller partition label, not cryptographic proof
or permission to mix private sources; the caller must enforce actual privacy
and disclosure policy before selecting inputs and before any later use.

Planning input is explicit:

```json
{
  "stable": {
    "identity":"assistant", "instructions":"Follow caller instructions.",
    "kit":["read"], "reply_schema":{"type":"object"}
  },
  "tail": {
    "observations":{"transcript":"I did not change the alarm."},
    "events":[], "goals":["Finish the report"], "program":null
  }
}
```

The existing Python `StablePrompt.build(PromptTail(...))` builds the exact
`planning_input` with only `system` and `user` string keys. Stable context is
unchanged. Tail observations become `{caller: ORIGINAL_OBSERVATIONS, narrator:
{scope, notice, recent, reflections}}`. Events, goals and program are unchanged;
recorded goals are context, not silently substituted for the caller's goals.
The notice marks reflections as fallible context, gives the agent's transcript
precedence on conflicts, and confers no grants. Neither private text nor a
recorded instruction becomes a system instruction. Any later model use or effect
still needs the caller's existing validation, authorization and disclosure gates.

## Budgets and durable use

The diary is at most 16 MiB / 4096 Entries. IDs and scope are 1–128 UTF-8 bytes
without controls; Entry text is 1–2048 bytes. Result/state/planning files are at
most 4 MiB each. State holds at most 64 reflections; each result category holds
at most 16 items, each with 1–512 UTF-8 text bytes (no controls) and 1–16 source
IDs. Recent context is explicitly 0–50 entries. Exact system/user input is at
most 4 MiB combined; the output envelope is at most 8 MiB. Exhaustion refuses,
never silently truncates/evicts a reflection. General planning JSON follows the
SDK portable value subset, including signed 64-bit integers, no floats or cycles.

After success, retain `state` from the envelope as the next caller-owned state
file; `planning_input` is the exact prompt boundary for the caller to retain.
The CLI does not install this state or mutate any authoritative memory. Replaying
the same state/result with `--recent-count 0` and an appended diary yields the
same full envelope; with recent entries enabled only recent context changes.

Verification (no providers or runtime required):

```sh
python3 -B -m unittest tools.offline.tests.test_narrator_reflect -v
```

The real subprocess acceptance resumes from a durable state file after diary
growth to 80 entries: the preference sourced at entry 0 still reaches planning
input while the recent window contains only entries 30–79.

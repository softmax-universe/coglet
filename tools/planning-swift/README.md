# Offline planning input compiler

This standalone Swift 6 package consumes the existing `CogletSurface` library;
it does not change the SDK manifest or any wire/security contract.

```sh
swift test --package-path tools/planning-swift
swift run --package-path tools/planning-swift coglet-plan \
  --template template.json --tail tail.json [--catalog-config catalog.json]
```

Remove the bracketed optional arguments when not using a catalog. Successful
stdout is one JSON object plus newline, with exactly the string keys `system`
and `user`, suitable as the existing gateway input. Nothing is dispatched.
The command has no provider, network, ambient clock, grant or registration path.
All arguments are explicit file paths; argument pairs may appear in any order.
Missing, repeated or unknown flags refuse. No stdin or environment defaults.

## Supported input shape

All fields below are required. Unknown or duplicate decoded object keys refuse,
including keys written using JSON escapes. This applies recursively. Generic
JSON values in `reply_schema` and the four tail fields can contain null, booleans,
strings, integer numbers, arrays and objects. Fractional/exponent numbers are
not supported, even when mathematically integral. Integers must be in
`[-9007199254740991, 9007199254740991]`; catalog numbers must be nonnegative.
Object key identity is exact decoded UTF-8, not Unicode normalization.

Template file:

```json
{"identity":"planner","instructions":"Standing instructions","kit":["look","move"],"reply_schema":{"type":"object"}}
```

Tail file:

```json
{"observations":{"tick":1},"events":[],"goals":[],"program":null}
```

The command uses `PlanningPrompt` without catalog mode. Its system string is the
SDK's deterministic encoding of identity, instructions, ordered kit and reply
schema, not a raw copy of template-file whitespace. The standing system string
is byte-identical for the same template across changing tails, catalog modes,
history coverage and requested IDs. Strings retain decoded UTF-8 bytes, including
CRLF, decomposed Unicode and whitespace; no normalization or lossy decoding.

Optional catalog-config file:

```json
{
  "revision":7,
  "logical_time":10,
  "window":{"start":0,"end":10},
  "tools":[
    {"id":"look","schema":" {\"type\":\"object\"} \n"},
    {"id":"move","schema":"{\"type\":\"object\"}"}
  ],
  "history":{
    "revision":7,
    "coverage":{"start":0,"end":10},
    "complete":true,
    "invocations":[{"id":"call-1","tool_id":"look","time":1}]
  },
  "requested_ids":[]
}
```

`history` can instead be null. `complete: true` is the recorder's explicit
assertion that ALL invocations (including failed calls) in coverage are present;
the compiler checks consistency, not authenticity or completeness of that
assertion. Unknown/truncated history must use false or null. Only complete
history covering the entire window defers zero-use tools to names-only. Missing,
incomplete or insufficient coverage retains EVERY full schema. Malformed history
still refuses. Windows are nonempty, nonnegative, start-inclusive/end-exclusive;
coverage and requested windows must end at or before explicit `logical_time`.
Events must be ordered, uniquely identified and within recorded coverage.
History revision must match the immutable catalog revision.

`requested_ids` restores full schemas from this invocation's pinned `tools`, in
catalog order. Unknown/duplicate IDs reject the entire batch. Schemas are opaque
nonempty UTF-8 strings, not parsed/reformatted JSON or model-derived objects.
Decoding the returned user JSON recovers their exact original decoded bytes.
The input config is the caller-owned pin, not an authenticated hash. The command
never accepts replacement schemas through requested IDs and never changes files.
Deferral/restoration is presentation, NOT permission to disclose or invoke tools.
Callers retain disclosure consent, invocation grants and response validation.

Catalog mode calls `ProjectedPlanning`, wrapping only user observations with
`{"catalog":[...],"observations":...}`. It emits no local accounting/revision fields
in the gateway envelope. No token counts, cache hits, billing or live savings
are inferred. This is a bounded consumer slice of ideas
[#659](../../docs/ideas/context-guru-cache-aware-compaction-and-tool-deferral.md)
and [#381](../../docs/ideas/think-scheduling-and-prefix-cache.md), not their completion.

## Finite budgets and refusal behavior

- Regular files only (symlinks to regular files are supported); opened read-only
  and nonblocking, checked by descriptor before reading. Directories, FIFOs,
  sockets and devices refuse. Paths: at most 4096 UTF-8 bytes, no embedded NUL.
- Each file: at most 1 MiB, including whitespace. Read at most limit+1 bytes,
  checking again after reading to handle growth. Total read budget: 4 MiB.
- JSON: strict UTF-8, one value with no trailing data; at most 32 nesting edges
  from root and 65,536 values per file. No duplicate decoded keys, invalid escapes,
  unpaired surrogates, leading-zero numbers or non-JSON numeric forms.
- Catalog: SDK bounds of 128 tools, 64 KiB per schema, 1 MiB combined schemas,
  4096 invocations and 128 requested IDs. IDs: 1–128 ASCII `[A-Za-z0-9_.:-]`.
- Logical times and revisions: explicit integers, 0 through 2^53−1. No inferred
  wall time, floating point conversion, clock access or unbounded recursion.
- Serialized envelope plus its newline: at most 1 MiB. The entire result is
  buffered before stdout publication; this includes outer escaping, not just
  the combined SDK string lengths. No truncation or partial validation output.

Invalid input exits 1 with empty stdout and exactly
`coglet-plan: invalid or over-limit input` on stderr. Input contents, private
identities, paths and SDK error payloads never appear in diagnostics. Valid
input exits 0 with empty stderr. Resource bounds limit input processing; this
is not an OS sandbox or a wall-clock guarantee for malfunctioning filesystems.

The six named acceptance tests run real executable subprocess fixtures, compare
exact gateway strings, exercise history eligibility and pinned schema restoration,
check refusal privacy, and verify files remain unchanged. They perform no model
or provider calls. No shared CI configuration is modified.

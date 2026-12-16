# Caller-owned compacting planning inputs

`CompactingPrompt` explicitly composes `PrefixCompaction` with the gateway's
existing `{system, user}` string input shape. Nothing uses it automatically.
It sends nothing, summarizes nothing, and makes no cache-hit, token-cost, or
savings claim. This is a bounded Go assembly slice, not completion of the
broader context-compaction/tool-deferral idea.

Run the executable example locally, without a provider or credentials:

    cd sdk/surface-go
    go test -run '^ExampleCompactingPrompt$' -v

The example builds normal `PlanningPrompt` input, stages caller-produced prose,
changes the warm planning tail, activates at expiry, and compares a restored
request with the original. The expected output is checked by Go's example runner.

## Composition and refusal

1. Build ordinary structured input with `PlanningPrompt.Build()`.
2. Construct a `PrefixCompaction` over explicitly selected prose and a UTF-8 byte
   cut. Keep identity, kit, schema, grants and other structured constraints out of
   the compactable region. Use the planning system string as `stableSystem`.
3. Construct `NewCompactingPrompt(controller, stableSystem, inputByteLimit)`.
   The required inclusive limit is 1..262144 combined UTF-8 bytes, excluding
   gateway transport JSON framing. It is not a token estimate.
4. Produce a `PrefixSummary` externally against `Binding()` and explicitly call
   `Stage`. Stage alone never activates. Call `Assemble` with trusted logical
   milliseconds, caller-supplied occupancy units, and the planning user string.
5. Read `GatewayInput()` only on successful assembly. It returns a fresh map or
   nil: `PrefixCompactionNeedsSummary` never carries a fallback request. Do not
   send a request when nil or on error.

System bytes are exactly the controller prefix followed by the stable system;
user bytes are exactly the supplied tail. No delimiter is inserted; retain any
needed newline/separator in caller text. There is no parsing or re-encoding of
these strings. Warm tail changes cannot rewrite the prefix. The existing
controller owns expiry, inclusive occupancy ceiling, summary binding and
once-only activation. After activation the caller must explicitly stage another
summary or explicitly update trusted expiry; no keepalive is inferred.

Assembly works on a candidate controller. Invalid UTF-8, regressing clock,
invalid occupancy or a byte-budget failure returns no input and leaves clock,
generation and staged work unchanged. This includes a summary that grows the
prefix beyond the combined budget. A valid missing-summary observation commits
its clock but still carries no input. The zero assembler is invalid and the zero
assembly has no input. Errors contain fixed diagnostics, not private payloads.

Tail text is deliberately opaque (not required to be JSON). There is no nested
input parser, recursive traversal, record stream, or stdout writer in production
assembly. Its scan and output work are bounded by the byte limit. Build structured
tails through `PlanningPrompt`; callers remain responsible for bounding that
helper's input records/nesting before building them and for validating replies.
The subprocess test validates all input before publishing and verifies invalid
UTF-8 produces no partial stdout or payload-bearing diagnostic.

## Restart and ownership

Persist `Snapshot()` in trusted caller storage, then explicitly call
`RestoreCompactingPrompt`. JSON marshal/unmarshal of the snapshot is supported,
but the caller must bound its reader and decoding before allocating untrusted
text. Restore validates configuration and consumes the existing prefix restore
validator; it returns no partially usable assembler on refusal. Snapshots are
not authenticated and prove neither historical clocks/generations nor provider
cache state or authority. Never obtain grants or authorization from them.

Copies are independent values and returned maps/snapshots are defensive. Serialize
access to each mutable assembler and do not mutate caller inputs concurrently.
No dependencies, wire fields, provider adapters or defaults change.

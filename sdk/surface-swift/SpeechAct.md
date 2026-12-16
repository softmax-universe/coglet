# Standalone L8 speech-act codec

`CogletSurface.SpeechAct` encodes and decodes the same closed record as the
[guest Rust codec](../guest-rust/src/speech_act.rs) and
[Python codec](../surface-python/coglet_surface/speech_act.py):

    {performative, correlation_id, sender, recipient, payload}

This is standalone coordination data, not a registered Router or adapter
transport message. It does not grant authority, authenticate a sender, implement
conversation state, retries, or L9 grounding. Callers must bind identities to
an authenticated peer and enforce grants before acting. This implements only
the Swift codec slice of the [L8/L9 idea](../../docs/ideas/layered-l8-l9-agent-protocol.md),
not acceptance of that whole proposal.

## API

    import CogletSurface
    import CogletTypes

    let envelope = SpeechAct.Envelope(
        performative: .request,
        correlationID: String(repeating: "ab", count: 16),
        sender: "coglet:" + String(repeating: "01", count: 32),
        recipient: "coglet:" + String(repeating: "fe", count: 32),
        payload: [CBORMapEntry("method", .text("example.call"))])
    let bytes = try SpeechAct.encode(envelope)
    let decoded = try SpeechAct.decode(bytes)

The exact case-sensitive vocabulary is REQUEST, AGREE, REFUSE, INFORM, PROPOSE,
ACCEPT, REJECT, COUNTER_PROPOSE, QUERY, SUBSCRIBE, PUBLISH. Unknown names never
fall back to INFORM. Both identities must be `coglet:` plus 64 lowercase ASCII
hex digits; the correlation ID is 32 lowercase ASCII hex digits.

Payload uses `[CBORMapEntry]`, not a Swift Dictionary: distinct UTF-8 keys remain
distinct even when Swift String equality would normalize them. Encoding sorts
keys; decoded payload order is wire order, not the caller's original order.
`CBORValue` keeps booleans, uint64 and negative int64 separate without numeric
coercion. Text, arrays, maps, null and booleans are also allowed. See the
[common CBOR profile](../../spec/conventions.md#encoding) for deterministic
encoding and forbidden types. Duplicate keys, invalid UTF-8, nonshortest heads,
unsorted maps, indefinite lengths, trailing bytes and unknown/missing record
fields are refused, never normalized into valid input.

## Bounds and failures

- Complete encoded envelope: 65,536 bytes, inclusive.
- Payload depth: 16, with the root map at depth zero.
- Payload values: 1,024 including the root map, excluding map keys.
- Each payload text: 8,192 UTF-8 bytes; each payload key: 128 UTF-8 bytes.

Encode preflights the caller tree and exact encoded size before CBOR allocation.
Decode checks the frame cap, then scans lengths, depth and value counts without
materializing strings or containers before using the shared `CBORCodec` for
canonical profile decoding. No shared codec policy or frozen wire schema changes.
`SpeechAct.Failure` distinguishes `bounds`, `invalidCBOR`, `invalidEnvelope` and
`unknownPerformative`. Inputs violating multiple rules need not have a stable
failure precedence.

## Validation

    swift test --package-path sdk/surface-swift --filter SpeechActTests
    swift test --package-path sdk/surface-swift --filter 'Codec|CBOR'
    python3 scripts/check_structure.py

Tests pin Rust/Python-compatible golden bytes, full-width integers, all eleven
variants, exact/over bounds, Unicode byte boundaries and distinct keys, malformed
CBOR and declared-allocation refusals. They do not qualify transport or L9.

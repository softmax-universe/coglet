# Offline speech-act inspection

`coglet-speech-act` reads exactly one caller-supplied local regular file containing
one standalone L8 speech-act CBOR envelope and prints one compact JSON object to
stdout, followed by a newline. It uses the SDK's strict `DecodeSpeechAct` API;
it does not implement another CBOR parser or relax the frozen envelope contract.

From `sdk/surface-go`, with Go 1.23 or newer:

```sh
go build -o ./coglet-speech-act ./cmd/coglet-speech-act
./coglet-speech-act ./envelope.cbor > ./inspection.json
```

The command takes one positional file argument, not stdin or a URL. There are no
network operations, grants, routing, execution, conversation semantics, L9 checks
or live capture. Validation does not authenticate the claimed sender or recipient,
authorize effects, or establish that a conversation is valid. This is only an
offline diagnostic for the [bounded L8 codec slice](../../docs/ideas/layered-l8-l9-agent-protocol.md#shipped-scope),
not completion of Router/Presence integration or issue #662.

## Executable golden example

This creates the known empty-payload Rust/Go REQUEST golden envelope without any
external Python packages. Run these commands from `sdk/surface-go`:

```sh
python3 - <<'PY'
from pathlib import Path
raw = bytes.fromhex(
    'a56673656e6465727847636f676c65743a'
    + ('01' * 32).encode().hex()
    + '677061796c6f6164a069726563697069656e747847636f676c65743a'
    + ('fe' * 32).encode().hex()
    + '6c706572666f726d61746976656752455155455354'
    + '6e636f7272656c6174696f6e5f69647820'
    + ('ab' * 16).encode().hex()
)
Path('envelope.cbor').write_bytes(raw)
PY
go run ./cmd/coglet-speech-act ./envelope.cbor > ./inspection.json
python3 - <<'PY'
import json
from pathlib import Path
result = json.loads(Path('inspection.json').read_text())
assert result == {
    'performative': 'REQUEST', 'correlation_id': 'ab' * 16,
    'sender': 'coglet:' + '01' * 32, 'recipient': 'coglet:' + 'fe' * 32,
    'payload': {},
}
print('golden inspection passed')
PY
```

## Output and refusal behavior

Successful JSON has fields in this order: `performative`, `correlation_id`,
`sender`, `recipient`, `payload`. Payload object keys are sorted by Go's JSON
encoder, including nested objects. Integers are emitted as exact decimal JSON
numbers, including the full `uint64` and `int64` range; consumers must not round
these through floating-point numbers. JSON strings use Go's standard JSON
escaping. The same accepted input produces identical output bytes.

Successful output intentionally includes the payload and identities. Treat the
JSON as sensitive as the input; choose its destination accordingly. No input
path is included in the JSON.

The reader is limited before reading to `MaxSpeechActEnvelopeBytes + 1` (65,537)
bytes. The extra byte detects oversize files; at most 65,536 bytes are passed to
the codec. Strict validation rejects unknown/missing fields, wrong types, unknown
performatives, bad identities, malformed or truncated CBOR, noncanonical CBOR,
trailing bytes, and payload depth/count/text/key limit violations. These limits
are inherited from the SDK, not configurable CLI policy.

Exit status is zero only after validation and a successful stdout write. Usage,
input-read, validation, JSON-encoding, or stdout-write failures exit nonzero with
a fixed diagnostic on stderr, never echoing payloads, codec errors or input
paths. Invalid input emits no JSON. A downstream write failure can leave a
partial write at the destination; callers must check the exit status rather than
interpret a partially written file as success. Shell redirection may truncate an
existing destination even when input is invalid; use a temporary destination and
rename it after success if replacement must be atomic. Do not redirect stdout
over the input file.

## Black-box tests

```sh
go test ./cmd/coglet-speech-act
go test ./...
```

The tests build and execute the actual command, cover all eleven performatives,
independent golden bytes, deterministic full-precision JSON, malformed and
truncated inputs, closed-schema and performance bounds, the exact byte cap and
oversized files, usage and missing-file failures, and stdout-write errors
(`/dev/full` on platforms where available).

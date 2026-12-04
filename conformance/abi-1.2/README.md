# ABI 1.2 engine and request vectors

These additive, language-neutral WAT and JSON vectors exercise the explicit
staged-read **engine/codec slice**, not the full durable runtime protocol.
`read.wat` forwards three opaque bytes (`abc`): this intentionally tests import
wiring independently of a host request codec. `request.json` is the valid typed
request vector, including Unicode and the uint64 maximum.

| Vector | Default / DB engine | Explicit read engine |
|---|---|---|
| read.wat | unqualified | forwards `(100,3)` and host staging status |
| read-invalid-pointer.wat | unqualified | invalid pointer, no copied request |
| read-and-db.wat | unqualified | unqualified |

The same WAT vectors execute in WAMR and Wasmtime `tests/staged_read.rs`.
The request vector is validated by coglet-types and guest SDK tests; mutations
cover closed fields, owner/epoch injection, arrays, identifiers and byte caps.
The transform uses the distinct `r3-scalar-nan-read-v1` opt-in; its default profile
still denies the import. Publication qualification is not enabled.

See [the extension contract](../../spec/abi-1.2.md) for the unimplemented runtime
activation boundary. These vectors are not registered as a completed runtime
black-box suite and must not be counted as durable/read-reply qualification.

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
still denies the import. These engine-only vectors do not qualify publication.

See [the extension contract](../../spec/abi-1.2.md) for the runtime activation
requirements. The engine and codec vectors do not qualify durable read replies.

## Native runtime wire cases

The `runtime/` directory adds language-neutral cases for the successful and
aborted native guest routes. The harness drives the authenticated surface socket
of the runtime's subprocess fixture. An opaque bridge relays the frames
unchanged. The success case requires a second read from the guest after it
checks the exact terminal line in `/data/inbox.jsonl`. Production daemon activation
is separately exercised by `tests/support/daemon_guest_read.rs`, including
compiled-guest follow-up, authority cuts, restart and private offline replay.

Build the native runtime test executable and use its absolute path for
`COGLET_GUEST_READ_TEST_BINARY`. Set `TMPDIR` to an existing scratch directory
whose paths fit Unix socket limits.

```sh
cargo test --locked -p coglet-runtime --features native-engine --lib --no-run
conformance/run --cases conformance/abi-1.2 --suite runtime \
  --peer-role surface --contract-profile surface-0.2 \
  --impl 'python3 crates/coglet-runtime/tools/guest_read_fixture_bridge.py'
```

# User inbox contract, version 1

The `coglet-kinds` leaf contract `inbox` is declared in `/code/contract.json`
as `{"contract":"inbox","version":1}`. It is a stateful shared inbox, not the
runtime's event-delivery inbox. It introduces no transport, permission or host
operation. Existing contracts and their versions are unchanged.

## Messages

All calls use `{"kind":"inbox.ask","body":{"id":"request-id","query":...}}`.
The one closing answer is `inbox.answer` with the same id and
`result: {"ok": reply}` or `result: {"error": Failure}`. `Failure` is the
existing `{code, message, retryable}` type. Retryable means the effect certainly
did not run. Request identity is (sender path, id). Repeating an open request
must not repeat its effect; implementations may replay its original answer.
Use a fresh request id for a new operation. Responses and mutations commit
with the coglet state, using the normal step API.

`query` is an object tagged by `op`:

| op | Fields | Successful reply (`type` tag) |
|---|---|---|
| `put` | `entry: {id, content, labels?}` | `entry`, with the committed `entry` |
| `get` | `entry_id` | `entry`, with `entry` or null if absent |
| `list` | `after?`, `limit?` | `entries`, with an `entries` array |
| `remove` | `entry_id` | `removed`, with `existed: bool` |
| `get_rules` | none | `rules`, with `rules: {content}` |
| `set_rules` | `rules: {content?}` | `rules`, with the committed `rules` |

Entry ids are nonempty, opaque strings scoped to this inbox; a put replaces the
entry at that id. `content` is owner-defined JSON; missing `labels` means `[]`.
Removing an absent entry succeeds with `existed: false`. List returns ascending
lexicographic entry-id order, strictly after `after` if supplied, up to `limit`
(default 100, valid range 1..=100). Clients continue with the last returned id;
an empty page ends iteration. Pagination observes each request's current state,
not a multi-request snapshot. Invalid inputs return `invalid_request`, without
mutation. Storage/capacity failures use the existing Failure envelope.

Rules are owner-defined JSON, not runtime authority. Missing rule `content`
means `{}`; this empty value preserves the implementation's existing default
behavior. `set_rules` validates before atomically replacing the current rules;
invalid rules return `invalid_rules` and leave the previous rules intact.
A successful change applies to subsequent requests without restarting or
recreating the inbox; it does not retroactively rewrite entries. Each owner
must document its rule language and test its effects. The framework neither
executes arbitrary rules nor grants permissions from their contents.

## Compatibility and verification

Readers ignore unknown object fields. Missing optional fields retain the
stated defaults; writers omit empty labels and absent `after`. Required fields
and unknown operations fail decoding. A new operation or incompatible meaning
requires a new contract version, not a silent change to version 1. Old contract
registrations still resolve exactly as before. Old code cannot resolve the new
`inbox` declaration and must not be used to host it; existing inbox consumers
may adopt this API independently, without changing any other leaf contract.

Public Rust types are exported both by `coglet_kinds::inbox` and
`coglet_kinds::contract`. `inbox::conformance::check` runs common request/answer
checks through a supplied dispatcher against an isolated, initially empty
inbox. `inbox::conformance::check_rules` additionally checks a live replacement
and subsequent read using an owner-supplied valid, nondefault rule value.
These Rust helpers supplement, not replace, the language-neutral wire suite in
[`conformance/inbox/cases.json`](../conformance/inbox/cases.json). Every real
implementation and test double runs that same suite through the existing harness:

```sh
cargo build --locked -p coglet-kinds --example inbox_conformance
python3 conformance/run --registry conformance/impls-inbox.toml
python3 conformance/run --impl 'path/to/bridge --stdio' --suite inbox
python3 conformance/run --socket /path/to/inbox.sock --suite inbox
```

The bridge exchanges the above message values as deterministic CBOR using the
harness's existing u32be framing (a test adapter setting, not a new transport).
It unwraps/forwards messages to the implementation's normal dispatcher; it must
not synthesize expected answers. Each case gets an isolated, initially empty
inbox and default rules. No Rust imports are needed by the runner or bridge.
The suite checks all six operations, omitted fields, unknown fields, repeated
put, ordering, cursor boundaries, replacement, invalid limits and nonmutation.
[`spec/user-inbox/wire.json`](user-inbox/wire.json) pins message values and
CBOR bytes; Rust and Python tests independently check those goldens. These
handwritten SDK-kind vectors live beside this spec, not in `spec/fixtures/`:
that directory is exhaustively classified by `codegen/contracts.json` and
reserved for CDDL-backed schema families. Inbox has no generated schema family;
its wire behavior is checked by the inbox suite and its public Rust types.

Rules have no common nonempty language. The `inbox-rules-example` fixture opts
into the sample `{"example_label":"new"}` rule content used by the test double's
live replacement/readback case. Consumers may accept that sample as opaque test
policy or leave that case explicitly skipped and add cases exercising their own
valid/invalid rule language, atomic rejection and subsequent effects. A skipped
case is never a pass. The separate
[`conformance/impls-inbox.toml`](../conformance/impls-inbox.toml) registry claims
only the isolated in-memory SDK test double; it is not a deployed implementation,
persistent store or rule engine. Its pass does not qualify a consumer.

Helper regression tests remain in
[`sdk/coglet-kinds/tests/inbox_contract.rs`](../sdk/coglet-kinds/tests/inbox_contract.rs).
Owners additionally qualify their rule language, restart persistence and
authorization in their implementation's normal environment. No live service or
deployment is part of this contract.

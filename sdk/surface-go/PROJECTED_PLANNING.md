# Projected planning requests (opt-in, offline)

`NewProjectedPlanningCatalog` snapshots a revision and granted catalog using
[tool deferral](tool_deferral.go). Its `Assemble` method composes that projection
with [PlanningPrompt](planning_prompt.go), without changing either existing API
or any default path. It does not call a provider or the gateway.

## Request and local evidence

Only `request.GatewayInput()` belongs in the gateway's existing `request_body`:
a fresh map with exactly two string keys, `system` and `user`. `request.System`
and `request.User` are those exact strings. Never serialize the whole result as
the gateway body: revision, logical time, projection, expansion and accounting
are local evidence, not additional wire fields.

The system string is exactly `PlanningPrompt.Build`'s system string: identity,
instructions, ordered kit and reply schema. Changing observations, events,
goals, program, projection, history, time or requested expansion cannot change
it. Keep the standing kit stable; do not put a per-tick catalog in system fields.

The user string retains the existing observations/events/goals/program layout,
with observations wrapped as:

```json
{"observations":{"observations":"caller observation","tool_catalog":[{"id":"look"},{"id":"move","schema":"opaque original schema text"}]},"events":null,"goals":null,"program":null}
```

Catalog order is preserved. A deferred entry contains only its ID. Full schemas
are JSON strings, not interpreted JSON objects: decoding the string recovers the
original UTF-8 bytes, including whitespace, control characters and non-JSON
schema text. The separately returned `Projection.CatalogJSON` is the existing
deferral API's base64 representation, not the assembled user representation.

## Pinned expansion and refusals

Pass only tool IDs in `ProjectedPlanningOptions.RequestFull`. Expansion and the
full entries in the prompt come from the original pinned snapshot. There is no
replacement-schema input. Caller catalog mutations after construction and result
mutations after assembly cannot change future requests. A names-only stub grants
no authority; validate replies and current grants separately before execution.
Use a fresh snapshot and revision when granted schema bytes change. Revisions
are caller-assigned exact identifiers (the tool-ID grammar), not content hashes.

`ExpectedRevision` must match. Logical times are integers in the caller's history
domain, bounded by `MaxToolDeferralTime`, and must not regress from the supplied
`PreviousLogicalTime`. Policy and history coverage must end no later than the
supplied `LogicalTime`; windows remain start-inclusive/end-exclusive. No clock
is read and no last-time state is retained: callers carry that state themselves.
Missing, incomplete or insufficient history keeps every schema full. Invalid
history is refused even when marked incomplete, not silently ignored.

Unknown/duplicate expansion IDs, invalid catalog/history/policy/time, mismatched
revision and output overflow return an error and the zero request, never a
publishable prefix. `MaxInputBytes` is required, inclusive, and in
1..`MaxProjectedPlanningInputBytes` (16 MiB). It bounds `len(System)+len(User)` in
UTF-8 bytes, not outer transport framing. Inputs must be bounded by the caller
before assembly and must not be mutated concurrently. The helper is not a
streaming allocator limit, tokenizer, schema validator, cache or savings claim.
`Projection.Accounting` measures only the existing serialized base64 catalog;
`InputBytes` measures the assembled two strings. Neither measures billed tokens.

## Runnable offline example and tests

The executable example in [projected_planning_test.go](projected_planning_test.go)
constructs a pinned catalog, assembles a request, and shows the two-key gateway
map and names-only projection without network/provider calls:

```sh
cd sdk/surface-go
go test -run ExampleProjectedPlanningCatalog_Assemble -v .
go test -run ProjectedPlanning -v .
go test ./...
```

This is a bounded assembly slice of ideas #659 and #381, not cache-aware
compaction, scheduling, automatic pruning, grant changes, or provider savings.

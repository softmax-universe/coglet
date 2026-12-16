# Recorded tool deferral report

Standalone offline executable using the merged [Swift SDK](../../sdk/surface-swift/README.md).
It constructs `ToolCatalogProjector` and calls `ToolDeferral.project`; it does not
implement deferral or token-accounting policy. This is a reporting slice of
[idea #659](../../docs/ideas/context-guru-cache-aware-compaction-and-tool-deferral.md),
not completion of the broader idea or live prompt/provider integration.

From the repository root:

```sh
swift test --package-path tools/tool-deferral-swift
swift run --package-path tools/tool-deferral-swift < tools/tool-deferral-swift/Fixtures/recording.json
```

The command accepts no arguments and reads one JSON document from stdin. The
committed synthetic `Fixtures/recording.json` describes the complete input shape;
`Fixtures/expected.json` is its exact sorted-key JSON output, terminated by LF.
Every shown field is required, including explicitly nullable fields. Unknown
fields, duplicate keys (including escaped aliases), floats, negative input
numbers, noncanonical base64, invalid UTF-8 and malformed/truncated documents
refuse with status 1, empty stdout and a generic stderr message.

Input fields:

- `catalog`: immutable `revision` (UInt64), nullable `tokenCountBasis`, and `tools`.
  Each tool has `id`, canonical `schemaBase64` (opaque exact schema bytes), and
  nullable `suppliedSchemaTokens` / `suppliedNameTokens` (0 through 1,000,000,000).
  Counts describe one request's exposure under the caller's basis, not billed
  tokens or history-wide spend. A supplied count requires a non-null basis.
- `revision`: requested catalog revision, required to match the snapshot.
- `window`: caller-supplied logical `start` inclusive and `end` exclusive, with
  `0 <= start < end <= 9007199254740991`. No wall-clock reading or duration inference.
- `history`: null for absent history, otherwise `revision`, `coverage` (same window
  shape), boolean `complete`, and `invocations` (`id`, `toolID`, logical `time`).
  Completeness asserts all invocations, including failures, are present; this is
  caller provenance, not authenticated evidence. Incomplete/insufficient history
  keeps all schemas full with null invocation counts. Invalid history still refuses.
- `requestedIDs`: explicit IDs to present fully in this request only. No state is
  retained between invocations, nor does presentation grant invocation authority.

Output contains `projection` (catalog-order entries, exact full schema base64 or
`namesOnly` with null schema, and SDK accounting) and `ledger` (SDK Ledger fields
and rows). All unknown counts and basis are explicit JSON null, never omitted or
zero-filled. `accountingBasis` is `caller_supplied_token_counts` and
`measuredProviderSavings` is always null. `suppliedTokenOverheadSaved` is signed:
a names-only representation larger than the full schema gives negative savings.
Any contributing unknown makes the total null. Empty catalogs have zero totals.
Rows describe one exposure; the command does not write a trace or spend store.

Resource envelope, checked before publication:

- Input at most 4 MiB, read in bounded chunks; physical lines at most 131,072 bytes
  excluding LF (CR counts). Excess bytes are refused, never truncated.
- JSON nesting at most 8, at most 40,000 values, at most 16 fields per object and
  4,096 elements per syntax array; SDK-specific arrays additionally limit tools
  and requested IDs to 128, invocations to 4,096.
- SDK schema limits: nonempty, at most 65,536 bytes each and 1 MiB combined;
  IDs/basis use the SDK's 1–128 byte ASCII identity grammar.
- Output encoding has a conservative 16 MiB pre-allocation size bound. The
  complete output is buffered and published only after all validation succeeds.

The command never rewrites its input, connects to a network/provider, reads
secrets, reads a wall clock, injects a prompt, loads a remote schema, or changes
permissions. Callers still own schema validity, clocks, history provenance and
actual execution authorization. Command tests spawn the real executable with
file redirection and verify byte-identical replay, exact fixture output, explicit
unknowns, request-local expansion and atomic refusal boundaries.

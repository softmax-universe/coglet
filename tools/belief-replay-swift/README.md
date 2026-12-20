# Local Swift belief replay

A standalone Swift 6 package with a path dependency on the existing
[CogletSurface ledger](../../sdk/surface-swift/BeliefLedger.md). It only consumes
explicit caller-exported JSON and calls `BeliefLedger.reload`, `append`, `resolve`,
and `snapshot`. No Hub database, provider, network, text mutation, sensor/check
execution, automatic acquisition, or persistence is installed. No new ledger
algorithm or authority is introduced.

Exported claims, sources, verification names and cash-out results are caller
assertions, NOT authoritative evidence. Passing replay means those supplied bytes
satisfy the local SDK contract, not that a claim is true, fresh, authenticated or
permitted. A `check` string is data, never an executable command. This tool cannot
establish that the caller actually evaluated a proposed state.

## Run

From the repository root (Swift 6.0 or newer):

```sh
swift test --package-path tools/belief-replay-swift
swift run --package-path tools/belief-replay-swift belief-replay tools/belief-replay-swift/Fixtures/replay.json
# Or explicitly supply an export through stdin:
swift run --package-path tools/belief-replay-swift belief-replay - < tools/belief-replay-swift/Fixtures/replay.json
```

The fixture refuses transaction 0 (`cash_out_failed`), accepts transaction 1
(observation plus supersession edge atomically), and resolves to `b`,
`identity_required`, and `no_evidence`. Transaction 0's snapshot equals the initial
export; its attempted `b` is not retained, so transaction 1 can add `b`.

The only command argument is an input filename or `-`. The input file is read-only;
stdout is one compact sorted-key JSON report followed by a newline. The command
never writes a snapshot to disk. Exports/reports are private plaintext; callers
own their privacy and any explicit redirection/storage.

## Local input format (version 1)

The root requires exactly `version`, `initial`, `transactions`, and `queries`.
`initial` is an SDK version-1 snapshot object (`version`, `batches`), explicitly
exported by the caller, including all historical cash-out entries needed for
reload. An empty initial state is `{"version":1,"batches":[]}`. Initial history
must replay successfully before any proposal is attempted.

`transactions` is an ordered array of SDK batches. Each batch requires arrays
`observations`, `edges`, and `cash_out`, even when empty. Each batch is ONE atomic
transaction; the SDK validates its full proposed graph and cash-out results before
commit. Proposals continue after refusal, against the last accepted state.

- Observation: `id`, `entity`, `predicate`, `value`, `source`, `observed_at`;
  optional/null `verified` has `check` and `expected`.
- Edge: `from`, `to`, `relation` (`Supersedes`, `Refutes`, `Conflicts`),
  `effective_at`.
- Cash-out: `claim`, `check`, `result`.
- Query: exactly `entity` (string or null), `predicate` (nonempty string), `at`.
  Queries run against the final accepted history at explicit logical UInt64 time.

Unknown/duplicate JSON members, invalid scalar types, unsupported versions,
malformed JSON, and excess framing limits fail the whole input before replay.
No fields are silently truncated. Empty identity remains a typed query abstention.

## Reports and bounds

`transactions` entries contain zero-based `index`, `status` (`accepted` or
`refused`), the resulting `snapshot`, and (on refusal) a typed `refusal` with
`kind` and optional `detail`. SDK failures map to `limit`, `invalid`, `duplicate`,
`missing_endpoint`, `cycle`, `cash_out_required`, `cash_out_failed`, or `snapshot`.
A refused append is checked to leave the SDK snapshot byte-identical. Conflicting
observations are not necessarily refused: the SDK preserves them and returns a
read-time `conflict` with sorted candidate IDs. Timestamps do not select winners.

`resolutions` contain query `index`, `kind` (`belief`, `identity_required`,
`no_evidence`, `conflict`), `observations`, and `candidates` (empty when not
applicable). `snapshot` is the final accepted SDK history. Identical inputs and
SDK produce byte-identical output, including intermediate transaction snapshots;
this is local deterministic presentation, not a frozen wire/authentication format.

Exit 0 means a valid replay report, even if all proposed transactions refused or
queries abstained. Exit 2 emits only `{"error":{"kind":"..."}}` for
`malformed_input`, `input_limit`, `initial_state_refused`, `usage`, or `io`.
Malformed input never produces a partial snapshot. Do not interpret exit 0 alone
as all transactions being accepted.

The tool reads at most 2 MiB + 1 sentinel byte before rejecting oversized input;
JSON depth is bounded at 12 before Foundation parsing. There are at most 128
proposed transactions and 128 queries. Per-batch arrays are bounded by SDK
constants before typed decoding; the SDK enforces cumulative state limits:
256 observations, 512 edges, 4096 cash-out entries, and 1 MiB snapshots, with
128-byte identifiers/checks, 4096-byte values, 1024-byte expected/results.
Each intermediate snapshot is at most 1 MiB, so report size grows with the bounded
transaction count; these are finite payload limits, not a small exact heap ceiling.

## Named command integration tests

`CommandTests` launches the compiled executable using caller-owned temporary
exports, verifies source bytes are unchanged and no extra files are created:

- `testSuccessfulMultiOperationTransactionAndStableRepeatOutput`
- `testStaleCashOutAndDuplicateCauseFullAtomicRefusalThenContinue`
- `testTypedAbstentionAndConflictPreserveBothSources`
- `testMalformedUnknownDuplicateAndOversizedInputsNeverReplay`
- `testInvalidInitialExportAndMissingCashOutAreTypedRefusals`
- `testInitialExportNumericTokensAreNotNormalizedBeforeReload`

These tests exercise a local utility, not a Hub, live sensor, or authority boundary.

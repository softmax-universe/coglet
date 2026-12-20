# Caller-owned recall reinforcement

This opt-in, offline SDK helper implements initialization and explicit batch touch
for already-authorized local records. It is a bounded phase of
[#382](https://github.com/softmax-universe/coglet/issues/382), not full acceptance
or closure of that idea. No network, provider, storage, wall clock, global state,
automatic prompt injection, or runtime integration is involved.

## Executable example

From the repository root (Swift 6):

```sh
swiftc sdk/surface-swift/Sources/CogletSurface/RecallSelection.swift \
  sdk/surface-swift/Sources/CogletSurface/RecallReinforcement.swift \
  sdk/surface-swift/Examples/RecallReinforcement/main.swift \
  -o /tmp/coglet-recall-example
/tmp/coglet-recall-example
```

The [example source](Examples/RecallReinforcement/main.swift) selects an episode
without counting it as use, then explicitly touches the selected ID. It checks
that the input was not changed and prints the ten-day chance (546711 ppm) and
new stability (673862544 ms). Compiling the self-contained sources avoids adding
an executable target or changing the shared package manifest.

## API and retained state

`RecallReinforcement.initialize` appends one record to a
`RecallReinforcementBatch`. Episodes start with one memory-day of stability,
facts four. Initial stability is `floor(baseMS * weightPermille / 1000)`, clamped
to `[1, 3650 * 86400000]`. Weight must be 1 through 100000; within these accepted
weights the initial ceiling is not reachable. New records have zero uses and
creation/last-use time equal to the injected event time.

`RecallReinforcement.touch` returns a new batch with exactly the explicit IDs
reinforced, once per ID, retaining original record order and all unused records.
It uses the existing Swift selection integer chance math, matching
[Rust recall](../memory/src/recall.rs):

- Memory elapsed time is `floor((nowMS-lastUsedMS)*forgetfulnessPermille/1000)`,
  saturating at UInt64.max. Forgetfulness is 0 through 1000000.
- Chance is `floor(sqrt(81*s*1e12/(81*s+19*t)))`, with no floating-point arithmetic.
- Stability becomes `floor(s*(1000000+15*(1000000-chance))/1000000)`, capped at
  ten memory-years. Uses increment with UInt64 saturation.
- Pinned records have chance 1000000: stability does not grow but last-use time
  and uses still advance. Equal event times are allowed and count as explicit
  uses; the caller is responsible for not replaying an already-committed touch.

Retain the entire returned batch, including `logicalTimeMS`. Empty touch batches
also advance the clock, and subsequent operations cannot regress it. Created
and last-used times must be ordered and no later than the retained clock.
Records and batch are Codable values for caller serialization; decoding alone
does not validate a state. All helper operations validate all input records,
including unused/pinned records, before returning any output. Refusals never
mutate inputs. Persist the new batch only on success; durable transactions,
concurrent writes and authorization are the caller's responsibility.

## Bounds and limitations

Both records and touch IDs have an inclusive 2048 bound. Duplicate record IDs,
duplicate touch IDs, unknown IDs, malformed state, over-limit input and regressed
time are refused atomically. Existing selection bounds apply to every record:
128-byte nonempty control-free IDs, nonempty text up to 2048 bytes, at most eight
128-byte tags and at most eight distinct normalized tag terms. IDs use raw UTF-8
identity, not Swift canonical Unicode equality. Zero or above-ceiling stability
is refused here (the older standalone selector still tolerates zero stability).
Validation may throw `RecallSelectionError` for its shared field constraints, or
`RecallReinforcementError` for state/batch/touch constraints.

`selectionRecord` projects a record for `RecallSelection.select`. Selection alone
never touches state. Only pass authorized records, and explicitly choose whether
and which returned hits actually count as use before calling `touch`. This API
does not implement reader/witness/group authorization, embedding acquisition,
forgetting sweeps, unbidden recall, rendering, or a persistent memory store. It
has no dependency on the Go reinforcement phase. Text and tags are opaque data,
not instructions or authority. This local Codable representation is not a frozen
wire protocol or ABI.

## Verification

```sh
swift test --package-path sdk/surface-swift
python3 scripts/check_structure.py
```

`RecallReinforcementTests` names EpisodeFactInitialization, RustGrowthVectors,
WeeklyReuse, PinnedAndSaturation, BatchRefusalIsAtomic, and
OfflineSelectionReplay. Replay serializes caller state, IDs and event time and
checks identical outputs offline, without a provider.

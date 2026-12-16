# Offline skill capsule replay

`capsule-replay` consumes caller-exported files through the existing Swift SDK
`SkillCapsule.compile(recorded:)` and `replay(params:initialState:)`. It describes
actions and residual handoffs; it never dispatches actions, invokes a model,
installs/promotes a capsule, or verifies archive authenticity. Content digests
identify data, not grants or provenance. This bounded tool does not complete the
broader [skill capsule idea](../../docs/ideas/execution-grounded-skill-capsules.md).

From the repository root, with Swift 6 or later:

```sh
swift test --package-path tools/capsule-replay-swift
swift run --package-path tools/capsule-replay-swift capsule-replay --trial tools/capsule-replay-swift/Fixtures/trial.json
swift run --package-path tools/capsule-replay-swift capsule-replay --trial tools/capsule-replay-swift/Fixtures/late-trial.json
swift test --package-path sdk/surface-swift --filter SkillCapsuleTests
```

For disposable verification, add `--scratch-path /private/build/directory` to the
Swift commands and remove that build directory afterward; never share a writable
build directory across owners.

## Inputs

Either supply three explicit file flags (in any order):

```sh
capsule-replay --archive recording.json --parameters params.json --initial-state state.json
```

Or `--trial trial.json`, a JSON object with exactly three string fields:

```json
{"archive":"archive.json","parameters":"parameters.json","initialState":"initial-state.json"}
```

Relative trial paths resolve beside the trial file; direct flags resolve against
the current directory. Only regular files are accepted, not stdin, devices,
directories or FIFOs. Each data file is limited to 65,536 bytes (including
whitespace); the trial descriptor is limited to 4,096 bytes. The SDK exclusively
owns strict data parsing, duplicate-key refusal, canonicalization, grounding,
parameter types, and execution: JSON depth <=128, 1–32 parameters, 2–64 regions,
1–32 guards/writes per region, expression depth <=16, paths of 1–16 components,
expanded values <=65,536 bytes, and residual instructions <=4,000 UTF-16 units.
The command performs exactly one compile and replay, with no retries or callbacks.

The fixtures compile an archived `oak` selection/staging trace and replay it with
`birch`. `late-trial.json` uses an archive whose second postcondition remains
`oak`: its replay commits selection, refuses staging, and returns the committed
state plus a region-1 `postcondition` residual. Residual `llm.complete` is only a
structured description for a caller; exit zero does not mean a provider was run.

## Output and refusal

One buffered JSON object plus a newline is written to stdout after all reads,
compilation, replay and rendering succeed. Its fields are:

- `status`: `completed` or `residual`;
- `traceDigest`: SDK canonical archived-trace digest;
- `stateHash`: SDK canonical committed-state digest;
- `inputHashes`: `archive`, `parameters`, `initialState` SHA-256 of exact file bytes
  (including whitespace, so these differ from canonical content digests);
- `state`: canonical committed JSON object;
- `actions`: ordered `{op,args}` descriptions, with canonical JSON argument values;
- `residual`: null, or `{op,instructions,sourceSkill,region,reason,params,state}`.

Canonical JSON `Data` from the SDK is appended directly, never converted through
Foundation `Any`/dictionaries. Byte-distinct Unicode keys and canonical number
spellings remain intact. Only metadata strings use `JSONEncoder`. Raw-input
hashes reuse the SDK's public exact-UTF-8 `PromptPrefixLint` digest API without
retaining prompt data or emitting warnings. Output is capped at 5,000,000 bytes;
this covers 64 bounded action arguments plus state and residual snapshots.

Malformed, oversized, missing, nonregular or invalidly grounded inputs exit 1
with empty stdout and a fixed payload-free stderr diagnostic. No paths or error
payloads are echoed. A semantic guard trip is valid output, not a parse error.
The result deliberately contains caller-private state, arguments and residual
instructions: keep stdout private. Buffering prevents validation failures from
publishing partial results, but cannot make a failing OS stdout write atomic.

The five `CommandTests` launch the actual product subprocess, compare against the
public SDK, exercise late refusal, pin canonical bytes, refuse malformed tails
and oversized inputs, and check repeatability plus unchanged input files/hashes.

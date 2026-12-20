# Projected planning requests (opt-in)

`ProjectedPlanning` composes [ToolCatalogProjection.swift](Sources/CogletSurface/ToolCatalogProjection.swift)
and [PlanningPrompt.swift](Sources/CogletSurface/PlanningPrompt.swift) without changing either API
or enabling deferral in any existing caller. It is an offline presentation helper,
not a provider client, tool registrar, schema validator, authorization check or scheduler.
This bounded slice relates to ideas [#659](../../docs/ideas/context-guru-cache-aware-compaction-and-tool-deferral.md)
and [#381](../../docs/ideas/think-scheduling-and-prefix-cache.md); it does not complete either idea.

## Request and local metadata

The returned `ProjectedPlanningRequest` exposes exact `system` and `user` strings.
`gatewayInput()` returns exactly `["system": system, "user": user]`, matching the
existing gateway input shape. Nothing is sent automatically. The caller remains
responsible for disclosure consent, grants, budgets and reply validation.

The system string is byte-identical to the supplied `PlanningPrompt.build().system`:
identity, standing instructions, ordered kit and reply schema stay unchanged.
Only the user tail's observations field is wrapped:

```json
{"observations":{"catalog":[{"id":"look","presentation":"names_only"}],"observations":{"tick":1}},"events":[],"goals":[],"program":null}
```

Full entries have `presentation: "full_schema"` and a `schema` JSON string.
Catalog order is preserved. The schema string is opaque text, never parsed,
normalized or re-encoded as a JSON object. JSON-string escaping is required by
this framing; decoding the string recovers the original UTF-8 bytes, including
whitespace and canonically equivalent but byte-distinct Unicode. Non-UTF-8
catalog schema bytes refuse construction rather than using lossy replacement.
The kit remains the caller's standing verb list, not a changing schema catalog.

Revision, window, history eligibility, per-entry counts and supplied-token
accounting are available only in `request.projection`, outside the gateway map.
Accounting covers caller-supplied catalog counts, not full prompt/framing costs,
measured input tokens, provider savings, billing or cache-hit evidence. Unknown
counts remain unknown. Equal request strings are compared by UTF-8 identity.

## Admission and explicit expansion

Only tools with zero invocations in complete history covering the entire requested
window become names-only. Missing, incomplete or insufficient history keeps all
schemas full; malformed history still refuses. Caller-defined logical time is
nonnegative and at most `ToolCatalogWindow.maximumTime` (2^53-1); the requested
window and history coverage must end at or before that time. All clocks/coverage
are caller assertions, not wall-clock measurements or authenticated provenance.

To expand, validate a reply into an ID list and pass `expansionIDs` on the next
build against the same revision. Expansion uses `ToolCatalogProjector.expand`
and `project` against the immutable original catalog; there is intentionally no
replacement-schema argument. An expansion affects only that request, not future
builds. It does not authorize tool invocation.

Unknown/duplicate expansion IDs, revision mismatches, invalid logical time or
history, and output overflow throw before returning any request. The assembler
has no mutable cursor, budget, output sink or partial-publication callback; callers
should assign/publish only a successful result. Prompt/catalog/history inputs are
value snapshots and never mutated. The output cap counts combined UTF-8 bytes
of the two strings, including their internal JSON framing/escaping, but excludes
outer transport encoding. Default: 1 MiB; caller-selectable range: 1...4 MiB.
The cap is checked after building, so callers must also bound prompt input size
and nesting; this is not a streaming allocator or an input-memory limit.

## Runnable offline example

In an SDK client, add `import CogletSurface`. For the standalone source compilation
below, the three utility sources are compiled alongside the example instead.
No provider call or spend occurs.

```swift
import Foundation

let prompt = PlanningPrompt(
    identity: "planner", instructions: "Use the kit; request IDs to expand tools.",
    kit: ["look"], replySchema: .object([("type", .string("object"))]),
    observations: .object([("tick", .integer(1))]), events: .array([]),
    goals: .array([]), program: .null)
let rawSchema = " {\"type\":\"object\",\"description\":\"cafe\u{301}\"} \n"
let catalog = try ToolCatalogProjector(revision: 1, tools: [
    ToolCatalogSchema(id: "look", schemaBytes: Array(rawSchema.utf8))
])
let assembler = try ProjectedPlanning(prompt: prompt, catalog: catalog)
let window = try ToolCatalogWindow(start: 0, end: 10)
let history = ToolCatalogHistory(revision: 1, coverage: window,
                                 complete: true, invocations: [])
let deferred = try assembler.build(revision: 1, logicalTime: 10,
                                    window: window, history: history)
// Example of an already validated model selection: IDs only, no schema bytes.
let expanded = try assembler.build(revision: 1, logicalTime: 10,
    window: window, history: history, expansionIDs: ["look"])
precondition(Array(deferred.system.utf8) == Array(expanded.system.utf8))
precondition(Set(expanded.gatewayInput().keys) == Set(["system", "user"]))
let user = try JSONSerialization.jsonObject(with: Data(expanded.user.utf8)) as! [String: Any]
let observations = user["observations"] as! [String: Any]
let entries = observations["catalog"] as! [[String: Any]]
precondition(Array((entries[0]["schema"] as! String).utf8) == Array(rawSchema.utf8))
print(deferred.user)
print(expanded.user)
// Use expanded.gatewayInput() in the existing authorized gateway path.
// Keep expanded.projection local; no revision/accounting fields go on the wire.
```

From the repository root, with Swift 6 installed, extract and run that exact example:

```sh
EXAMPLE=$(mktemp -d "${TMPDIR:-/tmp}/projected-planning.XXXXXX")
export EXAMPLE
python3 -c 'import os,pathlib; text=pathlib.Path("sdk/surface-swift/ProjectedPlanning.md").read_text(); pathlib.Path(os.environ["EXAMPLE"], "main.swift").write_text(text.split("```swift\n",1)[1].split("```",1)[0])'
swiftc sdk/surface-swift/Sources/CogletSurface/PlanningPrompt.swift \
  sdk/surface-swift/Sources/CogletSurface/ToolCatalogProjection.swift \
  sdk/surface-swift/Sources/CogletSurface/ProjectedPlanning.swift \
  "$EXAMPLE/main.swift" -o "$EXAMPLE/example"
"$EXAMPLE/example"
swift test --package-path sdk/surface-swift --filter ProjectedPlanningTests
swift test --package-path sdk/surface-swift
```

# MCP and supervised macOS strategy skills

Editable deterministic `(obs, mem, params) => { act, mem }` strategies, Node 22+
ESM, zero npm dependencies or inference. This is an offline strategy library,
not an MCP server, native consent UI, vault, or desktop input driver. It imports
repository wire schemas directly. See [ADR-0049](../../docs/adr/0049-softmax-mac-companion-adapters.md)
and the [capability contract](../../spec/capabilities/browser-mcp-macos.md).

## Invocation and trust boundary

Import `runSkill` from [runner.mjs](runner.mjs) with a default strategy from
[skills/](skills/), or `runRequest` from [skill-recall.mjs](skill-recall.mjs):

```js
const result = await runRequest('query mcp tool', {
  transport: adapter.invokeFinal.bind(adapter),
  capabilities: ['mcp.bridge'],
  schemas: hostExportedSchemaBytes,
  params: { server: 'tasks', tool: 'get', account: 'work', args: { id: '42' } },
  signal: taskAbortSignal,
});
```

The embedding application supplies `adapter`, schemas and task signal. The
runner never starts servers, installs permissions, opens sockets or edits pins.
Its trusted options (NEVER guest `params` or tool-result text) are:

- `transport({op, args}, {signal})`: an already task-bound adapter client resolving
  ONLY the correlated final result, not an acceptance acknowledgment. Supports
  raw operation results, `{status: 'succeeded', result}`, and `action.outcome`
  wrapping that envelope in `payload`. Failed/cancelled outcomes stop the run.
  The host must enforce current reviewed manifests, grants, account isolation,
  argument validation, vault leasing and result scrubbing, and journal replay
  without re-executing external effects. Invalidate/abort the task on catalog or
  policy changes; there is no revision/digest parameter on `mcp.call` to invent.
- `capabilities`: explicit granted entries, default none. Supported operations:
  `mcp.catalog` / `mcp.call` require `mcp.bridge`, `mcp.write_call` requires
  `mcp.write`, `macos.script` requires `macos.automation`, and `macos.step` requires
  `macos.step`. MCP discovery is required even for macOS fallback.
- `schemas`: `{server, tool, schema_json}[]`, exported by the host from reviewed
  pins. `schema_json` must be the exact canonical JSON bytes whose SHA-256 the
  host advertises (not arbitrary reserialized or pretty-printed JSON). Discovery
  returns digests, not schema bodies; this option is not a new wire field.
  Digest mismatch, unsupported JSON Schema constraints, bad args or ambiguity
  refuse. The small validator supports local `$defs` refs, object/array/scalar
  types, required/additional properties, bounds, patterns, const/enum and
  anyOf/oneOf/allOf; it never downloads external refs or silently ignores unknown
  validation keywords. More complex tools require a different host integration.
- `hostPolicy` (fallback only): a trusted, complete, task-scoped semantic route
  assessment: `{complete: true, intent, target_bundle_id, otherAdapter, tools,
  scripts}`. `otherAdapter` is a boolean covering native/browser adapters;
  `tools: [{server, tool}]` lists ALL MCP tools covering this intent, even denied,
  unavailable or currently unlisted ones. `scripts` lists all applicable
  allowlisted descriptors plus their host-reviewed `sha256`. Descriptors are
  `{kind:'applescript', target_bundle_id, template_id}` or
  `{kind:'shortcut', shortcut_name}`. A missing/incomplete assessment refuses;
  do not construct an empty assessment just because lookup or access failed.
  The catalog has no app/intent metadata, and the wire has no script-allowlist
  discovery operation: the application must supply these facts separately.
- `inspectUI(target_bundle_id, {signal})` (UI only): a fresh trusted host-side
  assessment before dispatch, returning `{target_bundle_id, authDialog:false,
  secureTextField:false, systemAuth:false, label?}`. Unknown/protected state
  refuses ALL UI actions, not only typing. The real host must recheck the focused
  AX target atomically at execution; this preflight cannot prevent focus races.
- `maxOperations`: 0..256, default 32, including catalog pages; `signal`:
  AbortSignal. The host supplies operation deadlines and propagates Escape/Stop
  into cancellation of in-flight native actions, not merely a rejected Promise.
- `catalogLimits`: `{bytes, nodes}`, default 64 MiB / 262,144. A run-wide
  `CatalogBudget` reserves decoded structures, keys, string capacities, array
  slots, retained pagination cursors and projected server/tool nodes before
  catalog validation, cloning or accumulation. Failed reservations leave both
  counters unchanged and refuse with `resource_exhausted`. Pinned schema text
  and decoded schemas also share this allowance. These are conservative storage
  charges, not an exact JavaScript heap measurement; the embedding transport
  must separately bound frame sizes before decoding.
- `workLimits`: `{steps, depth}`, default 4,096 / 64 (depth cannot exceed 64).
  Schema support inspection and argument matching share one `Work` allowance
  per invocation, charging nodes, local dereferences, composition/enum branches
  and structural equality. Exhaustion refuses with `resource_exhausted`, even
  when a later alternative could match. Neither option can come from guest params.

These are trusted embedding contracts, not a sandbox for arbitrary JavaScript.
No `params` field can supply route evidence, consent, grants or schema pins.

## Strategies and fences

| Strategy / exact recall phrases | Structured params | Behavior |
| --- | --- | --- |
| `query-mcp-tool` / `query mcp tool`, `read connected app` | `{server, tool, account, args}` | Complete catalog discovery; exact read-only match; schema-checked `mcp.call`. |
| `stage-mcp-write` / `stage mcp write`, `change connected app` | `{lookup: {server, tool, account, args}, write: {server, tool, account, args, summary}}` | Successful read first, same server/account, then one isolated `mcp.write_call`. Explicit write args are not inferred from returned prose; caller chooses the lookup needed to verify its intended target. |
| `run-pinned-shortcut` / `run pinned shortcut`, `run pinned template` | A closed `macos.script` wire argument object | Only a matching reviewed pin, only when no typed adapter applies. Never guest script source. |
| `supervised-ui-step` / `supervised ui step`, `supervised macos step` | One closed `macos.step` wire argument object | Only when neither typed adapters nor allowlisted scripting applies, after fresh safe UI preflight. |

Recall matches a WHOLE phrase, case-insensitively; structured params stay separate.
Unknown suffixes, negations and free-form commands refuse without inference.

The runner reads every catalog page at one revision, rejecting cursor loops,
duplicate tools and inconsistent read/approval pairs. Calls name an explicit
observed account. Writes can never enter `mcp.call`; read failures never trigger
fallback. At most one non-read effect (write, script, or UI step) is admitted per
run; looping reads remain bounded by the operation budget. No errors are retried.

Every write unconditionally awaits the HOST's person confirmation; every GUI
step unconditionally awaits its own HOST confirmation. No guest waiver or session
auto-approval field exists. The host owns `macos.gui` exclusivity, AX inspection,
TCC, process/Team-ID self-target exclusions and Escape key release. The library
also rejects `com.softmax.*` and `com.apple.systemevents` targets.

Current ADR-0049 S5b explicitly defers Shortcuts execution, even enrolled names.
`run-pinned-shortcut` therefore executes pinned AppleScript templates but returns
`shortcuts_deferred` for the valid Shortcut arm. It never invents a trust waiver
or downgrades an applicable-but-deferred Shortcut to GUI. Enablement needs a
future host contract change, not a strategy-only exception.

Never put passwords, OAuth tokens, keys or other secret material in guest args.
The host leases these from its vault; no secret-read capability is offered here.
The library rejects credential-like keys, Bearer strings and private-key headers
as defense in depth, not as a general detector for arbitrary secrets disguised
as ordinary text. The embedding app must keep secrets out of ALL input options.
`results` contains successful host-scrubbed receipts; operation logs contain names
only and failures do not expose raw exception/tool error text. The app owns public
result retention. Empty results can be valid reads; catalog-only completion is
`no_progress`, not successful task work.

Outcomes: `completed`, `refused`, `stopped_by_user`, `budget_exhausted`,
`no_progress`. Escape/Stop flags, cancellation and `macos.interrupted` halt without
retry; auth dialogs hand off as `refused` / `credential_handoff`. A script's
nonzero exit or truncated output is not success. Partial receipts remain visible
but never authorize automatic replay of a write.

## Usage-driven schema deferral (offline, opt-in)

`deferral.mjs` is a presentation helper, not a runner stage: nothing in
`runSkill` calls it, and it never changes grants, pins, wire shapes or recorded
history. `project()` takes the granted catalog, pinned schemas, a bounded cursor
chain of `{server, tool, seq}` usage events and `{window, mode}`. In `observe`
(default) every digest-verified schema is presented and the report lists what
`enforce` would defer; in `enforce`, tools with zero uses in the last `window`
sequence units become names-only stubs. Catalog order is preserved so unchanged
entries keep their bytes. `expand()` materializes one schema only from the
current catalog entry whose `schema_sha256` matches the schema text (revoked,
unknown, ungranted, missing, ambiguous or mismatched tools refuse). Schema text
and history are charged to `CatalogBudget` before they are retained.

Savings are reported as `utf8_bytes` of the actual serialized projection. No
exact tokenizer exists in this repository, so `tokens_saved` is `null`
(`unknown_no_exact_tokenizer`). Cache-aware compaction and live provider hit
rates from #659 are not covered here.

## Offline verification

```sh
node --test skills/macos-mcp/tests/*.test.mjs
python3 scripts/check_structure.py
python3 scripts/check-assets.py
```

Tests use synthetic adapter final outcomes to exercise schema pins, pagination,
read/write isolation, routing priority, pinned templates, deferred Shortcuts,
auth refusal, Escape/Stop, malformed receipts, budgets and deterministic recall.
They do not qualify live SaaS accounts, signed helpers, consent cards, AX/TCC,
hardware Escape, or real macOS execution. No wire/catalog changes are included.

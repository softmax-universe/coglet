# Generic Observer and Coach

Dependency-free Node.js 22+ evaluation tools, adapted from the evaluation loop in
CraftMax PRs [424](https://github.com/softmax-universe/craftmax/pull/424) and
[426](https://github.com/softmax-universe/craftmax/pull/426). No Minecraft, browser,
LLM, credentials, fixed guest count, product text heuristics, or CP connection is
required. These are offline/observational tools, not a native acceptance gate.

## Run

From the repository root:

```sh
node --test tools/observer/test/*.test.mjs
node tools/observer/observer.mjs --episode tools/observer/test/fixtures/passing.json --out /tmp/observer-pass
node tools/observer/coach.mjs --scorecard /tmp/observer-pass/scorecard.json --ledger-dir /tmp/observer-curriculum
```

Use a private, caller-owned output directory; episode recordings can contain
private prompts, errors and UI data. Generated files are mode 0600 and newly
created output directories are mode 0700. Do not commit recordings or ledgers.
The checked-in fixtures are authored controls, not live model/native evidence.

Live mode takes the exact SSE endpoint, with no assumed product route:

```sh
node tools/observer/observer.mjs --url http://127.0.0.1:3000/events --duration-s 60 --usage usage.jsonl --trace trace.jsonl --ui audit.json --out /tmp/observer-live
```

The consumer stops after the observation interval or SIGINT/SIGTERM. Early stream
closure, a second snapshot, malformed data, cancellation and audit exceptions
produce observation defects. There is no reconnect or action retry. Final output
is episode.json, scorecard.json and scorecard.md; each file is atomically replaced
but the three files are not a transactional group. Exit codes: 0 pass, 1 fail or
invalid input, 2 incomplete. Output publishes at completion, not periodically.
Default limits: 1 MiB per SSE frame, 100,000 streamed events.

## Input contract (local harness v1, not a frozen wire protocol)

A product adapter supplies a normalized episode. Native CBOR trace/usage formats
must be translated by the product; these tools do not pretend arbitrary native
logs already implement this JSON contract.

- version: 1; id: stable episode identifier; runId: stable run identifier (defaults
  to id); mode: fixture/live/unknown; milestone: optional curriculum label.
- startedAt / endedAt: milliseconds since epoch or ISO date strings.
- events: array of envelopes with type, optional id, server_session, time/at,
  and data. IDs deduplicate within a server session; id-less events are distinct.
  Timestamped history is clipped to the episode interval; untimed events are
  explicitly assigned to that episode by its adapter.
- initial.coglets: named health rows; expectedCoglets optionally lists required
  names. Later coglet.status events upsert data containing name, health, errors.
  healthy and available projected rows count as healthy. Unknown/unavailable
  health and absent expected names fail. Empty health is incomplete.
- bus events carry data.event with type, ok and ms; llm.complete bus events or
  direct llm.complete envelopes supply model latency. Send each completion once,
  or use the same event ID/session if mirrored. Failed hops, error events,
  failed trace.action result / action.result events and uncertain intent.report
  receipts become reliability defects. Action-result mirrors likewise need a
  shared event ID/session. No effect is inferred from a submitted action.
- turn.latency data contains id and input_to_hud_ms, submit_to_ack_ms,
  submit_to_first_reply_ms, submit_to_first_action_ms. Upserts move a turn to the
  end of arrival order. Each milestone reports nearest-rank p50/p95 over the last
  four turns; absent/invalid samples are incomplete, never zero latency.
- usage: timestamp and nonnegative prompt_tokens per completed model round.
  Rows are clipped and sorted; prompt total, first/last, peak and growth are
  reported. A row/round count mismatch is incomplete. Use one provider/component
  stream per episode; the generic tool does not assume a model-port name.
- Optional usage diagnostics: `call_id`, `provider`, `route`, `coglet`,
  `prefix_digest`, `kit_digest`, and provider-measured `cached_tokens`. Identifiers
  are opaque 1..128 ASCII characters (letters/digits initially, then letters,
  digits or `._:/@+-`); digests are lowercase 64-character SHA-256 hex, never
  prompt or kit text. Adapters must supply digests, not prompt content. Explicit
  null/invalid optional fields refuse input, including clipped rows. At most
  100,000 usage rows are accepted. A supplied call ID must be unique within its
  provider/route (mirrored rows are not silently counted twice). No automatic
  correlation with completion events is claimed.
  `cached_tokens` must be a nonnegative safe integer no greater than a safe
  integer `prompt_tokens`; invalid counts refuse input, never become zero.
  Omitting cache fields preserves existing pass/fail and completeness rules.
- `efficiency.prefixCache.routes` groups by provider/route (null means unknown),
  reporting calls, prompt samples/total, measured calls/prompt total, and measured
  cached total. `tokenCoverage` is cached tokens divided by prompt tokens only
  for calls with provider measurements, not all calls. `measurementCoverage` is
  measured calls / calls. Missing cached totals and zero-denominator token
  coverage are null; measured zero stays zero. Unsafe measured integer sums refuse.
  Legacy prompt-only aggregate overflow is null with `promptTotalExact: false`,
  without changing the core verdict.
- `efficiency.prefixCache.coglets` groups by provider/route/coglet and counts
  prefix and kit comparisons/changes independently between consecutive calls in
  timestamp order. Missing route/coglet prevents comparison; missing digest
  breaks that digest's chain. Equal timestamps do not establish order, and
  comparisons touching either side of a tied group are skipped. Changes
  are diagnostic churn, not a defect; digest equality never implies a cache hit.
  Only counts/identifiers, not digests or prompt text, enter these summaries.
  JSON and Markdown contain the same diagnostics. Authored fixtures verify
  arithmetic and reporting only, not live cache improvement. Scheduling, queue
  measurements, producer layout and provider instrumentation remain out of scope.
- ui: checked plus boolean uiParity and memoryParity and optional violations.
  parityChecks can replace the required boolean names, e.g. timelineParity and
  detailsStable. A missing check is incomplete; false or violations fail. Live
  observeLive accepts an async inspect(endpoint) hook for a product's actual S8
  audit. CLI --ui consumes an already-recorded audit, not a fresh browser check;
  its provenance/freshness is the caller's responsibility. It does not prove UI
  parity merely from telemetry being present.
- observerErrors: collection/read/audit failures, always defects.

SSE snapshot frames contain initial coglets/latency and optionally recent_events
with timestamps. Other event types carry envelopes (or data for the named SSE
event). SSE comments, multiline JSON, Unicode and all standard line endings are
supported. Offline --trace appends normalized event JSONL, --usage replaces usage,
and --ui replaces the parity audit. Replay parses every row, including a complete
last row without newline; live file reads ignore an uncommitted non-newline tail.
Malformed complete rows stop replay or become live observation defects.

## Scorecard and curriculum ledger

scorecard.json uses coglet-episode-scorecard/v1, preserving episode/run identity,
mode, reliability, efficiency, S8 parity, coverage.missing and typed defects.
Any defect fails; missing evidence without defects is incomplete. Measurements
are descriptive: no hidden latency/token threshold claims performance acceptance.
A product may layer its own acceptance thresholds over these measurements.

Coach ranks defects by severity times affected episode count and emits JSON
proposals containing ready-to-submit Kanban card payloads. Incomplete episodes
produce a missing-evidence proposal. It includes only episode/run references and
scorecard digests, never trace/UI/prompt content. Root-cause is a typed hypothesis
(defaulting to defect code), not a model-inferred diagnosis.

Required invariant: append-only curriculum history and no repeated proposal for
the same lane/category/rootCause. Suggested mechanism: coach locks the ledger
directory around read/dedup/append, then writes a unique create-only JSON record.
Do not modify/delete prior records. A leftover .writer-lock after a crash requires
checking that its writer is no longer active before removal. Invalid records stop
analysis; they are not silently ignored. --dry-run reads history without appending
(a temporary writer lock is still used). Different lanes have distinct keys.

```sh
node tools/observer/coach.mjs --scorecard /tmp/observer-live/scorecard.json --ledger-dir /tmp/observer-curriculum --lane coglet --existing cards.json --dry-run
```

--existing is an optional JSON array of cards with lane and
metadata.observer_coach.key. Ledger entries reserve emitted proposal keys, even
before filing: repeat analysis returns duplicates, not fresh cards. A pass does
not automatically resolve an old defect, and a terminal card does not erase
history. Reopen or explicitly version the rootCause if recurrence needs a new
fix. Proposals are retained in their original ledger records for reconciliation.
There are no automatic CP writes; an authorized caller reviews payloads and uses
the existing Kanban API with their idempotency_key. Filing success or fix landing
is not inferred from emitting a proposal.

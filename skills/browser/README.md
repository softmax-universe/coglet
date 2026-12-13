# Chrome extension strategy skills

Editable deterministic `(obs, mem, params) => { act, mem }` strategies for the
Coglet browser adapter. Node 22+, pure ESM, no npm dependencies, no inference and
no page JavaScript. All changes in this pack live in `skills/browser/`.

## Boundary and invocation

Import `runSkill` from `runner.mjs` and a default strategy from `skills/`, or
`runRequest` from `skill-recall.mjs`. Supply:

- `transport({ op, args }, { signal })`: a trusted, already task-bound public
  Softmax browser adapter client. Resolve only the correlated final outcome,
  never `action.accept`. Return the operation's result object, a common
  `{ status: "succeeded", result }` / `{ status: "failed", error }` outcome, or
  an `action.outcome` event wrapping that common outcome in `payload`.
- `capabilities`: explicit granted entries (`browser.control` and, if granted,
  `browser.sensitive`). Default is no grants, not ambient permission.
- `params`: strategy-specific structured arguments below.
- Optional `signal` (AbortSignal), `maxOperations` (default 100), `maxRepeated`
  (default 3), and `health: { inference, route }`. A rejected/unavailable inference
  route yields a typed zero-operation outcome; deterministic skills do not call
  inference themselves. Do not put credentials in these health fields.

Example application call:

```js
import { runRequest } from './skills/browser/skill-recall.mjs';
const result = await runRequest('extract tables https://example.org/catalog', {
  transport: browserAdapter.invokeFinal.bind(browserAdapter),
  capabilities: ['browser.control'],
  signal: taskAbortSignal,
});
```

`browserAdapter` is the embedding application's adapter client, not supplied by
this pack. This library does not open a socket, start a native task, enroll a
browser, request origin access, manufacture consent nonces or call MV3's private
`prepare_commit` protocol. The host owns task begin/end, per-origin allowlists,
retained-tab ownership, navigation fencing, grants, signed Native Messaging and
an unconditional native confirmation card for every `browser.commit`. Wire
contracts remain unchanged; see the [browser specification](../../spec/capabilities/browser-mcp-macos.md)
and [closed schema](../../spec/messages/browser.schema.json).

The runner accepts exactly open/snapshot/extract/batch/commit/keep. Arguments and
receipts are checked against the repository schema (imported directly, not a
second handwritten wire schema). Large CBOR u64 tab/nav identifiers must arrive
as `bigint`; unsafe JSON numbers are rejected rather than rounded. Recall's text
parser accepts only safe decimal integer tokens. Use the structured API for full
u64 identifiers. Transport correlation and task identity stay with the trusted
client; a result cannot be validated as correlated from its browser body alone.

## Safety and outcomes

- No `browser.eval`, arbitrary selectors, scripts, secret reads, raw pixels or
  guest consent waivers. Closed wire records reject unknown fields.
- A protected snapshot (`[redacted]`, or a credential/payment/passkey label)
  immediately produces `browser.keep` with `why: "waiting"` and a typed
  `credential_handoff` prompt. No extraction or strategy invocation sees that
  tree. Truncated control trees likewise require user handoff. One safety keep
  may exceed the work-operation budget; no extra page effect is admitted.
- Normalized observations remove textbox values and all protected values. Only
  configured row combobox values matching one of the two known selection tokens
  (at most 256 characters) are exposed as `selectionValue` for idempotent
  selection verification. Arbitrary editable ARIA combobox text is omitted.
  Extraction results normalize host-owned TSV into
  `rows`; article text stays text. Neither is evaluated as HTML or JavaScript.
- Batch steps are a conservative subset: click/hover/check/type/select/scroll/
  wait_for with live refs. Coordinates, unanchored keys and banner dismissal
  are refused because their target cannot be safely classified from this tree.
  Known sensitive labels never enter a batch, even with a sensitive grant.
  The host still enforces barriers for hidden submit semantics/custom handlers.
- Final send/delete/archive/approve/submit is always one `browser.commit`, never
  appended to a batch. A success receipt is required. Declined commits are not
  retried. Navigation invalidates refs; re-anchoring uses unique labels in a new
  snapshot. Partial batches are not blindly replayed. Errors/dialogs stay latched
  through unrelated successful reads/keeps/batches; they cannot become success
  without an audited explicit escalation.
- A task always returns `outcome`: completed, stopped_by_user, refused,
  credential_rejected, inference_unavailable, budget_exhausted or no_progress.
  Handoffs are `refused` plus a typed `prompt` (not false success). Empty output,
  zero-step completion and unchanged pagination are explicit no-progress cases.
  Results also contain operation names (not fill values/error secrets) and
  normalized extraction results. The embedding application displays the outcome
  and prompt on its task card and owns retention of any extracted public data.

## Strategies and parameters

Common initial target: `url` (opens in the host task group) or `tab_id` (snapshots
an already task-joined tab); optional `taskLabel`. Exact unique accessible labels
are required. Missing or ambiguous targets refuse rather than guess.

### open-and-extract

`mode: "article" | "text" | "tables" | "links"`, `maxBytes: 1024..65536`,
`nextLabel`, `maxPages: 1..100`, `keep` (default true).

Open, snapshot, extract, optionally click an explicitly named Next control and
refresh, then retain with `why: "result"`. The wire has no extraction cursor:
there is no invented offset/cursor or arbitrary attribute selector. Truncation
requires handoff and unchanged content stops pagination. `maxPages` bounds work;
it is not a promise that the website has that many pages.

### fill-form-safely

`fields: [{ name, value: string }]` (1..100), optional `submit` label and `summary`.
Textboxes use `type`; comboboxes use `select` with the option's actual value.
Batches have at most 20 steps and refresh before later chunks/final submission.
No `submit` stages the form and retains the result without submitting.

Checkbox/radio requests hand off with `selection_state_unavailable`. This is
intentional alignment with the current MV3 implementation: ordinary input
checkboxes appear as `textbox`, snapshots have no checked bit, and `check`
actually toggles rather than ensuring checked. Boolean fields never silently
become text or toggle an unknown state. Protected fields anywhere in the requested
field list stop all filling before the first batch.

### triage-list-and-commit

`match` (case-insensitive literal substring), `action` (final control label),
optional `summary`, and an observable selection contract:

```js
selection: {
  rowPrefix: 'Row: ',
  selected: 'yes',
  unselected: 'no',
  countTemplate: '{count} selected',
}
```

For lists exposing native select controls, the skill idempotently selects matching
rows and deselects nonmatching preselected rows in bounded batches. It refreshes
and verifies every public combobox value, then requires a noninteractive global
selection-count label matching the intended count before one final commit.
Missing count, hidden extra selections, unsupported values or unchanged state
produce typed handoff/no-progress, never an optimistic commit.

Generic checkbox inboxes cannot safely automate selection with the existing
public schema. They retain with a typed prompt before any selection/commit.
The user may select directly and then explicitly request the final action via
recovery. No checked-state wire field or host behavior is invented in this pack.
This strategy does not claim arbitrary Gmail-style checkbox/paginated inbox
selection support; the safe observable-selection variant is exercised offline.

### compare-tabs-table

`urls` (2..20), optional `taskLabel` and `maxBytes`.
Open each task-grouped page, snapshot, extract host-owned tables and retain.
Return `data.pages: [{ url, title, rows }]` in input order for comparison.
URL/title are the public page attributes; arbitrary DOM attributes are not part
of the host contract. A truncated page never yields a completed comparison.

### recover-barrier-or-dialog

`tab_id`, `stop: "dialog" | "navigated" | "permission_denied" | "conflict" | "error"`,
optional `resumeTarget` or explicit `commitTarget` plus `summary`.

Always get a fresh snapshot. Navigation may re-anchor a named non-sensitive
control for one batch. Permission/error barriers require explicit final-action
intent for one native-confirmed commit, otherwise retain/wait. Native dialogs
always hand off: some hosts cannot accept them; a marker/snapshot is not dialog
acceptance. Any repeated recovery barrier retains rather than looping.

## Deterministic recall grammar

Recall uses the closed `// phrases:` index in the five strategy sources; tests
verify index parity. Commands start with one of those phrases (case-insensitive).
Target is an unquoted URL or `tab <decimal>`. Quoted field values never change the
navigation target. The parser must consume the entire controlled-language command;
unknown/negated clauses, duplicate options and malformed field assignments refuse
before dispatch rather than silently dropping words. Unsupported/incomplete
requests refuse with no inference:

```text
extract tables https://example.org/catalog next "Next" pages 3
extract links tab 7 without keep
fill form safely tab 7 "Name"="Ada" "City"="Paris" submit "Send" summary "Send registration"
archive matching "Invoice" tab 7
triage list tab 7 match "Invoice" action "Archive" rows "Row: " selected "yes" unselected "no" count "{count} selected"
compare tabs https://example.org/a https://example.org/b
recover navigation tab 7 resume "Details"
recover browser barrier tab 7 commit "Delete" summary "Delete selected rows"
recover browser dialog tab 7
```

The short archive example deliberately hands off if selection is unobservable.
Use structured parameters for complex strings/options rather than expecting
open-ended language understanding. This is not an LLM fallback or a way to infer
an irreversible action from page content.

## Offline verification

```sh
node --test skills/browser/tests/*.test.mjs
python3 scripts/check_structure.py
python3 scripts/check-assets.py
```

Tests consume every existing [golden browser wire fixture](../../spec/fixtures/browser/cases.json),
including valid/invalid boundaries, and simulate public host receipts with actual
MV3 role/redaction/TSV shapes. They exercise happy flows, no-inference recall,
credential/2FA/payment handoff, partial progress, navigation/dialog recovery,
selection verification, declined/missing-grant commits, Stop, budgets, invalid
receipts and zero-step failures. These are offline contract/strategy tests, not
qualification of a signed extension, real browser DOM, Native Messaging, native
consent UI, origin policy or deployed device behavior.

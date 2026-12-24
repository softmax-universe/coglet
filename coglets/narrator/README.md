# Narrator guest

A runnable Rust guest over the ordinary frozen guest ABI. It consumes explicit
`narrator.command` inbox events, persists the existing `coglet-memory` Diary and
Trace encodings, and writes deterministic host-readable request/output files.
This is a bounded integration of [idea #328](../../docs/ideas/narrator-diary-and-run-aligned-compaction.md),
not completion of the whole tracking issue.

## Run offline synthetic replay

From the repository root, with the pinned Rust toolchain (including
`wasm32-wasip1`) and existing WAMR build prerequisites installed:

```sh
cargo test --locked -p coglet-narrator --test guest
cargo test --locked -p coglet-narrator --test summarization
cargo test --locked -p coglet-narrator --test compiled -- --nocapture
```

The second command compiles `coglet_narrator.wasm`, applies the existing R3
transform, then actually executes fresh WAMR instances on every wake and replays
with Wasmtime. It compares every file byte against the native guest and both
engines. Inputs are synthetic; no provider, credentials, network or corpus is
used. Build only:

```sh
cargo build --locked -p coglet-narrator --lib --release --target wasm32-wasip1
```

## Delivery and private files

An existing host runner must deliver an ordinary inbox row whose enclosed event
kind is `narrator.command` and payload is one of these versioned envelopes:

```json
{"version":1,"command":{"op":"run_completion","run_id":"run-1","coglet":"own","outcome":"completed","at_ms":10,"facts":["built a blue moon"]}}
{"version":1,"command":{"op":"session_start","lines":50}}
{"version":1,"command":{"op":"compact","own":"own","runs_kept":1,"budget":1,"diary_lines":50,"batches":[{"run_id":"older","seq":0,"cost":5,"text":"I built a red moon."},{"run_id":"newest","seq":1,"cost":20,"text":"still working"}]}}
```

The runtime delivers the matching `runtime.inbox` wake with `{index,id}`. Inbox
indices begin at zero and new wakes in a batch must be contiguous and ordered;
old committed indices are no-ops, even after restart. Redelivery means the same
inbox index, not a newly appended duplicate run ID (which the SDK refuses).
`runtime.manage_step` is a no-op. Unknown events/commands/fields and gaps fail
closed. The host must supply only this component's commands in its inbox.

## Opt-in delivery from another coglet

Under [cogent messages](../../spec/cogent-namespace.md), a coglet of the same
cogent can report its own run. Nothing is on by default. The operator must:

- list `narrator.command` in the namespace file's `messages`, with both coglets
  as members;
- have the sender require `narrator.command` and be granted it;
- add `narrator.command` to the narrator's `subscriptions` and
  `required_capabilities`, and grant it. The shipped `manifest.json` has neither.

The sender emits an action with capability `narrator.command` and args
`{"to":"/narrator","version":1,"command":{"op":"run_completion",...}}`, where
`/narrator` is the narrator's name in that file. The router delivers it only
after the sending step commits. The runtime emits no completion event of its own:
a coglet that does not send one, and an aborted step, get no entry. A retry or
restart reuses the inbox row, so it adds no second entry.

```sh
cargo test --locked -p coglet-narrator --test delivery
```

Limits:

- Opting in lets every granted member send **any** narrator command. The guest
  checks neither the sender nor the `coglet` field. Do not give such a narrator
  `llm.complete` unless every sender may trigger `summarize`.
- A command the guest refuses, such as a new report that repeats a recorded run
  ID, aborts its step and leaves the cursor behind. Later wakes then fail with a
  gap, so the narrator stops recording. This follows from the code; no delivery
  test covers it.
- Messages flow only under the `cogent-host` binary. The test calls the same
  router over real journals and does not start that binary.

Private state:

- `/data/narrator-diary.jsonl`: SDK canonical, hash-chained entries.
- `/data/narrator-trace.jsonl`: SDK frozen Trace records; steps are inbox indices.
- `/data/narrator-cursor.json`: version, next inbox index and immutable byte offset.
- `/data/narrator-out-NNNNNNNNNNNNNNNN.json`: one immutable output per session or
  compaction command, with a zero-padded 16-digit decimal inbox position.

A session output contains `kind: diary_injection`, step, exact injection boundary
and text. A compaction output contains `kind: compaction_request`, step, whole-run
cut (batch count), summarized run IDs, diary boundary and the exact SDK `prompt`
string. If there is no eligible cut, `kind: no_compaction` and step are written.
The host runner reads these JSON bytes after transaction commit; it may use the
decoded `prompt` as its summarizer input. The offline `compact` command never
calls a summarizer. Neither command replaces a transcript with a model result. Compaction preserves the
entire newest run, even over budget; the SDK gives the own transcript explicit
precedence over diary context. Defaults: five retained runs, 50 diary lines,
unlimited cost budget. Outputs are never regenerated from later diary growth.

## Explicit asynchronous summarization

The opt-in `summarize` command takes the same `own`, batches and policy fields as
`compact`, plus a required `route` (host model routing name, 1–128 bytes) and
`llm_sender` (the configured trusted gateway's frozen source ID):

```json
{"version":1,"command":{"op":"summarize","own":"own","route":"narrator","llm_sender":"hub:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","runs_kept":1,"budget":1,"batches":[{"run_id":"older","seq":0,"cost":5,"text":"I built a red moon."},{"run_id":"newest","seq":1,"cost":20,"text":"still working"}]}}
```

Only a trusted local runner should configure/deliver commands. The runner must
have explicit authority to disclose these particular transcript/diary bytes to
its configured model route; selecting `own` is not cross-coglet disclosure
consent. No subscription or grants are installed by this component. The host
must grant ordinary `llm.complete`, retain keys, attribution, budget and routing
authority, and deliver the normal `llm.reply` inbox rows. No direct provider
HTTP, keys, ambient inference, or automatic live summarization is involved.

An eligible whole-run cut stages exactly the SDK prompt as `input.prompt`. The
request ID is the immutable command inbox row ID and correlation is the enclosed
event's correlation ID (both lowercase 32-digit hex). With no cut, it writes
`no_compaction` and stages nothing. `/data/narrator-out-NNNNNNNNNNNNNNNN.json`
records `summarization_request`, including the frozen cut, run IDs, diary
boundary, request/correlation IDs and immutable result destination.

`/data/narrator-summaries.json` persists pending identities and terminal outcomes
in the same runtime transaction as staging the model request. Restart/redelivery
never resends. Only a later wake with the configured sender, matching event
source, request ID and correlation can complete a pending request. Replies in
the request's own invocation cannot complete it before it was staged.
`status: succeeded` must contain a nonempty `output.text` of at most 16 KiB UTF-8;
otherwise completion is terminally rejected. The fixed
`/data/narrator-summary-NNNNNNNNNNNNNNNN.json` contains either `summary` with
text and frozen cut metadata or `summary_failed` with a bounded reason, not raw
provider errors. Late/duplicate/untrusted replies cannot overwrite that result.

Host refusal, failed/cancelled/expired replies and unusable output are terminal,
including retryable gateway failures. There are no automatic retries, timers or
resends. A missing/uncertain reply remains pending indefinitely: a restart is
not permission to try again. A new explicit command is a separate authorized
request, not recovery of the old one. At most 256 request identities are retained
for this private component lifetime; reaching that bound refuses new requests.

## Bounds and transaction contract

At most 16 wake events per invocation, 256 KiB per inbox row, 4 MiB each for diary
and trace. SDK identifier, fact, entry, batch and policy bounds also apply. The
shared inbox reader uses bounded range reads independent of lifetime inbox size.
State reads stop after 4 MiB plus one byte. Reaching a state limit refuses the
command rather than truncating history; hosts must provision a fresh private
component if they need another bounded lifetime.

All commands validate against in-memory staged Diary/Trace before any writes.
The existing runtime transaction must publish diary, trace, cursor, summary
ledger, output files and staged model effects together, or discard all of them
if the guest returns an error. Partial
state is refused, not reset. A nontransactional host is not a supported runner.
The test native overlay models that contract; the compiled replay uses the
existing restricted WASI harness, with no ambient filesystem access.

There is no automatic hub subscription, automatic summarization, automatic
cross-coglet private sharing (a sender chooses the facts it reports), runtime trace extension or deployment. SDK Trace and its digests are
component data and accidental-drift checks, not runtime-journal authentication.

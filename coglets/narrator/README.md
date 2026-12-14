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
decoded `prompt` as its summarizer input. No summarizer is called here, and the
guest does not replace a transcript with a model result. Compaction preserves the
entire newest run, even over budget; the SDK gives the own transcript explicit
precedence over diary context. Defaults: five retained runs, 50 diary lines,
unlimited cost budget. Outputs are never regenerated from later diary growth.

## Bounds and transaction contract

At most 16 wake events per invocation, 256 KiB per inbox row, 4 MiB each for diary
and trace. SDK identifier, fact, entry, batch and policy bounds also apply. The
shared inbox reader uses bounded range reads independent of lifetime inbox size.
State reads stop after 4 MiB plus one byte. Reaching a state limit refuses the
command rather than truncating history; hosts must provision a fresh private
component if they need another bounded lifetime.

All commands validate against in-memory staged Diary/Trace before any writes.
The existing runtime transaction must publish diary, trace, cursor and output
files together, or discard all writes if the guest returns an error. Partial
state is refused, not reset. A nontransactional host is not a supported runner.
The test native overlay models that contract; the compiled replay uses the
existing restricted WASI harness, with no ambient filesystem access.

There is no automatic hub subscription, live summarization, cross-coglet private
sharing, runtime trace extension or deployment. SDK Trace and its digests are
component data and accidental-drift checks, not runtime-journal authentication.

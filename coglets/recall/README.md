# Executable recall (trusted-local synthetic component)

This standalone guest uses `coglet_memory::recall::Store::apply` unchanged for
ranking, fixed-point forgetting, stability, perspective and unbidden cooldown.
It is separate from ADR-0048 index-v1: no index files, ordering, storage or
candidate-only replies change. This is a bounded integration of idea #382,
not completion of that tracking issue or a private-data admission service.

Only a trusted local installer/runner may install configuration and append the
ordinary immutable ABI inbox. Sender strings and `known_by` are NOT authorization.
Use synthetic data only: replies contain rendered text and scores. No network,
provider, subscription, disclosure/admission grant, or live deployment is added.

## Private files

* `/code/recall/install.json`: canonical serialized `commands::Install`, version
  1. Includes SDK configuration and at most eight source-to-writer/witness/reader
  bindings. Read on every wake; any change after first commit refuses. Caller
  payloads cannot provide writer, witnesses, known_by, reader or time.
* `/data/inbox.jsonl`: ordinary immutable canonical ABI rows. Enclosed event kind
  `recall.command`, payload `{ "version": 1, "command": ... }`. Commands are closed
  objects: `remember`, `embed`, `recall`, `unbidden`, `forget_faded`. See runnable
  synthetic fixtures in `tests/support/mod.rs` and `tests/compiled.rs`. Event
  logical_time supplies milliseconds; query seed is recorded input, not randomness.
  Embeddings are already-produced integer vectors in `embed` operations; there
  is no adapter call on initial execution or offline replay.
* `/data/recall.json`: one canonical state object atomically containing installed
  bindings, cursor, full SDK operation journal, SDK digest and latest bounded
  batch replies. Restore re-derives operations from retained inbox and installed
  bindings, applies all operations to a fresh Store and compares digest/replies.
  The digest is an equality checksum, not an authority or tamperproof hash.

Duplicates do not append history or write state. Gaps, unknown fields, bad
versions, changed history, missing inbox prefix and SDK validation failures
refuse before any write. Any host write failure must discard the ordinary
runtime overlay; this is not safe to call with nontransactional ambient FS I/O.
Consistent rollback or deletion of all state is not detectable by this component;
there is no new security boundary or recovery custody claim.

Bounds: 16 wakes/batch, 128 retained operations (including reads, embeddings and
sweeps), 1 MiB inbox, 16 KiB/row, 32 KiB install, 1 MiB state, 128 KiB latest
replies. The SDK's tighter record/query/vector limits also apply. Journal or byte
exhaustion refuses the entire batch; history is never truncated, even after a
forget sweep. No migration, inbox rotation or automatic retention is supported.
Whole-file reads allocate under host admission budgets before length checks.

## Reproduce from repository root

```sh
export CARGO_TARGET_DIR="${TMPDIR:-/tmp}/recall-private-target"
python3 scripts/check_structure.py
cargo test --locked --manifest-path coglets/recall/Cargo.toml --test guest
cargo test --locked --manifest-path coglets/recall/Cargo.toml --test compiled -- --nocapture
cargo clippy --locked --manifest-path coglets/recall/Cargo.toml --all-targets -- -D warnings
```

The compiled test builds the actual wasm32-wasip1 cdylib with bounded memory,
qualifies it with the existing R3 transform (without mutating Cargo output), and
uses the existing restricted WASI test overlay. Fresh WAMR instances execute
seven steps (remember, recorded embeddings, embedding-only recall, unbidden,
sweep, invalid abort) plus a duplicate. Independent WAMR replay and Wasmtime
must match native SDK state and reply bytes. Effects/adapter calls are forbidden.
The host discards failed overlays. This is real compiled-engine evidence, not
live device, private-corpus or deployment qualification.

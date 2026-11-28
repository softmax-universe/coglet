# Common views/focus wire conformance

`views-focus.scenario` is one language-neutral scenario. `common_wire.py` runs it
unchanged against either an already listening real app surface or the behavioral
mock. The existing Rust `app_surface_peer` is the schema-validating runtime-side
**driver**, not the surface under test. Neither scenario nor runner imports XCUI,
Swift state, Python model state, or a fixture clock.

The common scenario checks closed/open/read/window events, Settings general/audio
navigation and view events, actual two-row pagination (stable revisions, distinct
IDs/cursors, termination), focus/read/event, exact-envelope replayed receipts,
fixed invalid-schema and wrong-epoch refusals, fresh post-refusal reads, idle
heartbeat clock progression, close/event/null focus/empty controls and clean peer
exit. Receipt equality is not a claim of native callback-count coverage; the
existing native wire/AX tests remain additional witnesses.

`behavioral_mock.py` is a finite Settings model registered through the real
Python Surface SDK, with the real pinned catalog and authenticated Unix socket.
It changes semantic state and emits events; it does not script wire responses or
pretend to render native UI. Only the nine foundation operations are registered.
The immutable full catalog identity remains unchanged. Other routes and effects
are deliberately unavailable; this is not controls/settings/sensitive coverage.

From repo root:

```sh
cargo test --locked -p coglet-mock --example app_surface_peer -j 2
cargo build --locked -p coglet-mock --example app_surface_peer -j 2
# SOFTMAX_APP_PEER must name that compiled executable (absolute path).
SOFTMAX_APP_PEER=/absolute/repo/target/debug/examples/app_surface_peer \
  uv run --python 3.12 --with-requirements apps/softmax-mac/Surface/requirements.txt \
  python -m unittest discover -s apps/softmax-mac/Surface/conformance -p 'test_*.py' -v
# To preserve actual mock wire/report/commands, also supply a NEW absolute
# SOFTMAX_COMMON_EVIDENCE directory. Existing evidence is never overwritten.
```

Native endpoint: `AppSurfaceCommonConformanceTests.test_softmax_app_catalog_common_wire_conformance`
launches the real DEBUG app transport and invokes the same runner and default
scenario. It checks real bytes' runner/scenario digests and every step, retains
wire evidence and checks the closed durable SDK ledger. `project.yml` supplies
paths; the existing required Softmax Mac app unit/UI step executes it. The
behavioral-mock endpoint runs after the real Rust peer build in the same required
workflow and archives its evidence separately. No frozen harness case is edited.

Evidence boundaries: actual Linux mock integration and direct tests pass; native
compilation/execution of this new common test still requires its exact-head CI.
Passing mock output is never native AX coverage or full-PR approval. No permission,
identity, secret, audio, guest, provider or network mutation is selected here.

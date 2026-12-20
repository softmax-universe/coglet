# Common views/focus wire conformance

`views-focus.scenario` is one language-neutral scenario. `common_wire.py` runs it
unchanged against either an already listening real app surface or the behavioral
mock. The existing Rust `app_surface_peer` is the schema-validating runtime-side
**driver**, not the surface under test. Neither scenario nor runner imports XCUI,
Swift state, Python model state, or a fixture clock.

The common scenario checks closed/open/read/window events, Settings general/hotkey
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

Evidence boundaries: the views/focus foundation passed native queue run
[46181737759](https://github.com/softmax-universe/coglet/actions/runs/46181737759)
at merge `9100e7a5`. Later changes need their own exact-head native CI.
Passing mock output is never native AX coverage or full-PR approval. No permission,
identity, secret, audio, guest, provider or network mutation is selected here.

## Ordinary controls (slice 2/3)

`controls.scenario` is the second language-neutral scenario for the same runner.
The `controls` profile adds only `invoke` and `control_changed` to the original
nine operations, with no sensitive resource. `controls_mock.py` models the same
Settings controls through the real Python SDK. Each `change_control` step reads
the original value, chooses a genuinely different toggle/selection/text value,
invokes it once, checks a fresh committed event and exact readback, restores via
the ordinary action, then exercises retained retry receipts. Pressing the actual
Settings Voice & Shortcuts tab is checked through a resulting route/event/read. No test
imports the native or mock model into the oracle.

`test_softmax_app_controls_common_wire_conformance` runs that identical scenario
against the native app. `test_softmax_app_observe_and_control` independently
checks rendered checkbox, text and radio values plus a shared native button
callback count and replay non-duplication. No production UI currently registers
`set_value`; `OrdinaryControlVerbTests` exercises its generated contract and
committed event/readback along with all other verbs without inventing a slider
in the real app. Native controls execution remains pending the controls PR CI.

The existing required workflow discovers both mock tests. Set
`SOFTMAX_COMMON_EVIDENCE=/new/path` to retain views/focus evidence there and
controls evidence in `/new/path-controls`. The upload glob retains both.

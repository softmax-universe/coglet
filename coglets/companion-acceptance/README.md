# Attended ADR-0049 acceptance guest

`companion-acceptance` is a separate Rust guest-SDK reactor, not the production
Face, not a model, and not an autonomous companion. Its only entry is the normal
Wasm `handle`; effects go through `Context::emit` and the runtime's existing
catalog, per-operation grant, exclusive-resource, outbox and WAL checks.
It has no native/network imports, background work, model tools, timers or raw
credential access. It does not edit runtime history or manufacture outcomes.

A final transcript **exactly equal** to a configured `acceptance ...` phrase,
from the configured authenticated speech surface, selects one immutable reviewed
action. A matching `speech.start` must precede it. Partials, foreign sources,
model/tool/inbox messages, unstarted/closed utterances, old sequences and unknown
phrases do nothing. State contains only sequence/utterance/step fences, not
transcripts, screen content or tool results. Host denial aborts the step; there
is no automatic retry. Successful staging is not native completion.

## Retired Mac acceptance harness

The RC16–RC20 Mac installer, transcript seam and release resource bundle have
been retired. This guest remains a standalone SDK test fixture; it is not
packaged by the app release or admitted through a dedicated RuntimeHost profile.
Deferred end-to-end qualification is tracked in
[issue #708](https://github.com/softmax-universe/coglet/issues/708).

## S1–S5 operation selection

Each command has `{"capability":"...", "args":{...}}` and must name an operation
in the plan's `operations` list. Add only what the attended row needs:

- **S1:** `speech.speak_chunk`, `speech.session_open`, `speech.session_close`.
  Provider session arguments are `{session:<32 lowercase hex>, route:gemini_live}`
  (or `openai_realtime`) and `{session:<same id>}` for close. A session opens only
  on its explicit command, never silently at startup. Provider readiness,
  enrollment, audio permissions and real round-trip/acoustics remain host checks.
- **S2:** `screen.capture`, `screen.document`. Capture stays native/private;
  this driver does not read frame contents or disclose them to a model.
- **S3:** `overlay.point`, `overlay.highlight`, `overlay.card`, `overlay.sketch`,
  `overlay.figure`, `overlay.edit`, `overlay.pause`, `overlay.resume`,
  `overlay.clear`. `overlay.surface` is selected explicitly by the installer
  only when overlay actions are selected. Sketch `script_v1` and figure execution
  retain the normal isolated worker, budgets, schema and native sandbox gates.
- **S4 browser:** `browser.open`, `browser.snapshot`, `browser.extract`,
  `browser.batch`, `browser.screenshot`, `browser.keep`, `browser.close`,
  `browser.commit`. No eval or direct bridge access. Canonical extension
  installation/authentication and per-request sensitive consent remain mandatory.
- **S4 MCP:** `mcp.call` and **independently** `mcp.write_call`. Use exact server,
  account, tool and `args_json` from the normally enrolled managed host; add a
  user-visible `summary` for writes. Never place tokens or OAuth credentials in
  the plan. MCP operations are admitted to the runtime but **excluded** from
  the speech adapter's grants: the authenticated MCP helper gets its own finite
  native-approved grants. When selecting either MCP action the installer also
  requires explicit, mutually distinct `--router-surface surface:<64 hex>` and
  `--mcp-surface surface:<64 hex>` identities (also distinct from speech).
  It creates their bindings and a private, identity/catalog-fenced initial MCP
  ledger using the same frozen codec/state as `provision_mcp_identity.py`;
  it does not start a helper, register a WorkLink, or manufacture router grants.
  The app's normal MCP Settings flow must enroll/review the real backend and
  approve its finite operation selection before attachment. This larger hex-Wasm
  publication uses a 4 MiB configuration bound only for the explicit attended
  profile bound to these installed IDs; production metadata retains its 1 MiB
  limit and all private-file, no-symlink and ledger identity checks.
- **S5:** `macos.script`, `macos.step`. The latter independently selects
  `macos.gui`; script-only selection cannot acquire GUI authority. Accessibility,
  target bundle binding, preflight/consent, native step budget and human-input
  interruption remain in the native adapter.

The five immutable catalogs compose only under the explicit
`/code/acceptance/config.json` selector with matching manifest, binding,
operation and resource selections. Production and historical browser/Face-work
admission branches are not widened. This profile does not select browser-work
registration or claim private browser-return/model-disclosure qualification.

## Executable verification

```sh
CARGO_TARGET_DIR=target/companion-acceptance \
  cargo test --locked --manifest-path coglets/companion-acceptance/Cargo.toml
```

These guest tests do not qualify native OS, browser, MCP, provider or audio effects.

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

## Release and explicit installation

The normal release script builds this guest, applies the existing R3 publication
transform/validator, and includes an **inert** `CompanionAcceptance` resource
bundle *before* app signing/notarization. It includes the Wasm, publication
provenance, five original digest-pinned catalogs, this guide, example plan, and
standalone Python installer. Packaging it does not change the normal runtime,
guest, bindings, provider selection, grants or consent defaults.

For a source build (Rust `wasm32-wasip1` required):

```sh
python3 apps/softmax-mac/tools/install_companion_acceptance.py \
  --build-bundle "$TMPDIR/CompanionAcceptance"
```

For a signed release, use its bundled installer. Review and copy `example.json`
to `acceptance-plan.json`; choose exact local binding identities and replace
`display_id: 0` with the actual attended display ID. The example deliberately
contains **no MCP write, GUI automation or provider enrollment**. Commands use
literal arguments, not a substitution language; choose fresh stream/session IDs
when testing a new speech session. Native schema/semantic checks still apply.

```sh
bundle="/Applications/Softmax.app/Contents/Resources/CompanionAcceptance"
parent="$HOME/Library/Application Support/Softmax"
# Parent must exist. This NEW sibling leaves the production runtime untouched.
acceptance="$parent/acceptance-runtime"
python3 "$bundle/install_companion_acceptance.py" \
  --guest adr0049-attended-v1 --config "$HOME/acceptance-plan.json" \
  --output-dir "$acceptance" --wal "$acceptance/runtime.wal" \
  --grant speech.speak_chunk --grant screen.capture \
  --grant overlay.sketch --grant overlay.figure --grant overlay.clear \
  --grant browser.open
```

The installer requires **every exact selected operation** to be independently
repeated as `--grant`; missing, extra, duplicate and wildcard selections fail.
The directory must be new (including no preexisting symlink), the WAL absolute
and inside it. Files are owner-only. Reinstallation over history is refused;
there is no migration, overwrite, WAL reset or permission inference.

Quit the existing app normally, then use the supported release selection:

```sh
open /Applications/Softmax.app --args \
  --companion-acceptance-directory "$acceptance"
```

This explicit launch selects the separate install, including for the app-owned
MCP attachment. A normal launch without the flag continues using production.
Do not run two copies against one runtime directory. Stop/disable the runtime,
use the native kill/revoke controls, or quit the acceptance app to revoke its
connection. Releasing a catalog or selecting a capability is never TCC, browser
sensitive-operation consent, MCP helper enrollment or provider-disclosure consent.
The normal finite grant leases, native per-call gates, interruption and resource
kill paths are unchanged. Removing an operation requires a fresh explicit install,
not editing an active config/WAL; live SDK grant revocation also fails closed.

## Scripted transcript seam (no audio)

When launched with `--companion-acceptance-directory`, the app also polls
`<directory>/acceptance-transcripts.txt` (owner-only regular file, no symlink,
at most 64 KiB). Each newline-terminated line that starts with `acceptance `
(ASCII, at most 96 bytes, no surrounding whitespace) is delivered once through the
same `RuntimeHost.submitTranscript` path as local speech, so a person need not
speak. Lines present at launch are ignored and an unterminated tail waits. The
guest's exact-phrase match, catalogs, grants, TCC and consent checks are unchanged;
a normal launch without the flag has no such reader. Screen Recording, microphone
permission and a real Escape keypress remain attended steps.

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
COGLET_ACCEPTANCE_BUNDLE="$TMPDIR/CompanionAcceptance" \
  python3 -m unittest discover -s apps/softmax-mac/scripts/tests \
  -p test_companion_acceptance_provisioning.py -v
CARGO_TARGET_DIR=target/companion-acceptance \
  cargo build --locked -p coglet-runtime --features native-engine --lib
python3 apps/softmax-mac/tools/test_companion_acceptance_runtime.py \
  --bundle "$TMPDIR/CompanionAcceptance" \
  --library target/companion-acceptance/debug/libcoglet_runtime.so
```

The last command uses compiled guest Wasm in real WAMR through the normal C
service, validates all selected action families against their pinned schemas,
revokes the action grants using protocol frames, checks journal checksums and
reopens the WAL without replaying effects. It performs **no native OS, browser,
MCP or provider effects** and is not physical acceptance. On macOS additionally
run `AcceptanceSurfaceProvisioningTests` in `apps/softmax-mac/Runtime`, then the
signed-release and attended S1–S5 suite on the designated mini. Linux cannot
qualify Swift/AppKit compilation, notarization, TCC, acoustics or native effects.

# Softmax app Settings and safety conformance

Catalog: `apps/softmax-mac/Surface/catalog.v1.json` (unchanged).
Contract: ADR-0030; ADR-0009 M-C: observations are runtime/supervisor only.

## Named proofs

- `softmax_app_settings_read_write`: `SettingsSafetyWireTests.test_softmax_app_settings_read_write` drives the real Swift SDK/Unix surface against the compiled Rust `coglet-mock` peer. Five mutable settings use the same registered binding/setter as SwiftUI. Every write must emit the corresponding changed event and match `state.settings`; XCUI independently checks the rendered sound-cues checkbox before acknowledging the runner. The complete seven-key Settings read inventory is checked. Launch-at-login requires separate authorization and remains adapter-refused; hotkey capture remains adapter-refused (an OS capture session is not a synchronous setting setter).
- `softmax_app_sensitive_controls_refused_without_capability`: the native tests run the exact same wire oracle with and without an explicit sensitive resource grant. They inspect mounted sensitive controls and require ordinary `invoke` refusal even with the extra grant. An advertised/selected sensitive operation does not confer its separate resource; an SDK/socket unit regression checks that case directly. The pairing dialog is an authorized positive; ordinary controls cannot be invoked through `invoke_sensitive`.
- `softmax_app_secrets_never_observable`: the native secure-field test writes empty, distinct nonempty, edited and cleared values through the real setter. Reads and changed events must always report `redacted`; focus reads are exercised too. A DEBUG-only independent witness reads the actual SwiftUI State binding and emits only a name and equality boolean, so a no-op setter cannot pass on redaction alone. Private mode-0600 expectation inputs are outside attached evidence. A separate fixture injects generated identity/invitation material through the real HubAccount/HubConnection representation, without Keychain/network access. All decoded observations and raw wire output must exclude the canaries. The scanner has positive leak-injection negative tests.

`test_settings_safety.py` executes the same runner against the Python SDK behavioral endpoint and the real compiled Rust peer. This is catalog/wire conformance, **not native macOS qualification**. On main, `softmax-mac-deep-gate` requires this suite and the native XCTest bundle; parsing Swift source or portable package tests is not a substitute for that job.

## Fail-closed execution boundary

The installed-operation allowlist now includes `set_setting` and `invoke_sensitive`, but installation, manifest selection, grants and resource leases remain separate checks.

Adapter invocation of quit, runtime restart, updater/install, identity unenrollment/sign-out, enrollment, microphone consent, login-item mutation, macOS Settings/deep links, QR import and input-monitoring consent stays refused until its real asynchronous/OS terminal path is qualified. The shared native user actions are unchanged. Existing fenced command implementations remain available to native users; no adapter terminal success is synthesized for them. Source guards check refusal before the external-effect call, and mounted wire cases check representative sensitive classifications and refusal both with and without the separate capability. Unmounted controls remain unavailable, never implicitly authorized.

## Run locally

```sh
cargo build --locked -p coglet-mock --example app_surface_peer
SOFTMAX_APP_PEER="$PWD/target/debug/examples/app_surface_peer" \
  uv run --python 3.12 --with-requirements apps/softmax-mac/Surface/requirements.txt \
  python -m unittest discover -s conformance/softmax_app_settings_safety -v
```

Native Settings policy XCTests live in `SettingsPolicyTests` (`SoftmaxStatusMenuTests`).

Native evidence is produced by `SettingsSafetyWireTests` in the existing macOS app test scheme. Public evidence contains wire observations, sanitized command metadata, result hashes and boolean native witnesses, never the private secure input or credential fixtures. The Release whole-bundle audit checks the new witness markers are absent, with Debug positive controls.

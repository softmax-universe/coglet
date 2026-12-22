# Views/focus foundation and ordinary controls

Foundation PR [#180](https://github.com/softmax-universe/coglet/pull/180) merged
at `9100e7a56b411ecb87ea3c43d168584270ca5c30`. Its nine-operation boundary was:

- reads: `softmax.app.state`, `softmax.app.controls`;
- events: `softmax.app.view_changed`, `softmax.app.focus_changed`, `softmax.app.window_changed`;
- actions: `softmax.app.navigate`, `softmax.app.open_window`, `softmax.app.close_window`, `softmax.app.set_focus`.

The controls slice adds ordinary `softmax.app.invoke` and
`softmax.app.control_changed` to installed manifest selection. Registering a
callback alone never grants an operation or resource. The reviewed 13-operation
catalog, exact distribution bytes and pin remain unchanged. Settings writes,
sensitive dispatch and credential-secrecy qualification belong to slice 3/3;
those operations remain refused by this slice's production provisioning.

## Qualified foundation evidence

The exact merged foundation passed merge-queue native run
[46181737759](https://github.com/softmax-universe/coglet/actions/runs/46181737759),
job [141092694014](https://github.com/softmax-universe/coglet/actions/runs/46181737759/job/141092694014).
This includes all 14 `testCatalogCoverage*` tests, the intentionally omitted
registration negative control, `test_softmax_app_observe_views_and_focus` and
`test_softmax_app_catalog_common_wire_conformance`. Orb custom-action-owner,
passive HUD and Quit Cancel/reopen are no longer unqualified gaps. Specifically
identified OS alert controls are outside the app-owned semantic tree; there is
no broad exemption for app dialogs. These are foundation results, not evidence
that a later controls implementation has passed native CI.

`AppSurfaceWireTests.test_softmax_app_observe_views_and_focus` uses the real
Swift SDK socket and coglet-mock runtime-side peer, with independent native
Settings navigation/focus witnesses. It checks fresh event marks, readbacks,
exact retry receipts and a closed durable ledger. The same external
`views-focus.scenario`/`common_wire.py` runs against the native app and a real
Python SDK behavioral surface in `softmax-mac-deep-gate` CI on main. The Rust peer
is a validating runtime-side driver, not a substitute app surface.

## Controls qualification boundary

`test_softmax_app_observe_and_control` adds native text/checkbox/radio-value
witnesses and a real shared button callback count with retained retry. The
`controls.scenario` runs unchanged against both native and behavioral-mock
endpoints. Native execution of these **new** tests must be established by the
controls PR's exact-head CI; source presence or Linux tests are not native proof.
The DEBUG wire proof explicitly selects `views_focus` (default), `controls`, or
`settings_safety`. Neither ordinary profile carries a sensitive resource.

The separate top-level `conformance/softmax_app_views_focus` reference cases are
manual-only partial schema/action examples, not the required native/mock proof.
They do not qualify reads, committed UI events or native effects.

## Historical source custody

The prior broad proof is preserved at
`8289f3d147f4b7a7df10b7f22450acc727994996` on
`foundation/softmax-app-views-focus-t_01a2212a69aa60b2` and its parent
`7eb530492c914fe2e3b8e821149f04289ea62f44` on
`test/softmax-app-live-wire-t01`. A dormant DEBUG credential fixture remains
subject to Release exclusion auditing; its presence is not secrecy qualification.

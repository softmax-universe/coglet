# Native catalog coverage qualification gaps

Source investigation at `f1ffd497628f455291103a9788180f9c139214e7`, not native
execution or an acceptance waiver. Keep the explicit coverage ledger unresolved
until actual AX evidence passes. The existing welcome omission negative control
already removes a real native mount (`SoftmaxUITests.testCatalogCoverageDetectsNativeOmittedRegistration`);
do not recreate it or confuse it with that file's separate captured-evidence mutation.

## Qualified native checkpoints

Exact source `b76400f8362bab866e4edd2a9c9890dade90f46d`, native run
https://github.com/softmax-universe/coglet/actions/runs/46141056977:
`testCatalogCoverageMenuBarNativeStatusItem` passed (19.924s),
`testCatalogCoverageSignOutConfirmationCancelAndReopen` passed (24.649s), and
`testCatalogSignOutFixtureIsNotSelectedByDefault` passed (7.574s). The real wire
views/focus test, including absent-main assertions, passed (20.749s), and native
omitted-registration negative passed (24.038s). These results were independently
read from the full native log, not inferred from test source. App/UI passed;
Release exclusion failed separately. See root `FOUNDATION-STATE.md` for the
portable acceptance ledger and the precise artifact limitation.

Do not redo menu discovery or recreate the passing omission negative. Remaining
executable AX work is orb action-owner, passive HUD and Quit Cancel coverage;
full roles/verbs/hierarchy/dynamic-state completeness is not implied by the
passing checkpoints.

## Remaining presentation drivers

- **main**: no native main window currently exists. The real-wire
  `test_softmax_app_observe_views_and_focus` now asserts exactly one closed/null
  record, an empty successful controls read and no native `softmax.main` window
  before/after each attempted operation. Open/navigate fail with wire `unavailable`;
  closing an already-closed window is a successful no-op before host dispatch,
  not an unsupported error. These assertions passed in the exact b764 native run.
  Do not fabricate a screen or label this an actionable tree census.
- **orb**: `OrbButton.installVoiceAccessibilityAction` already exposes an actual
  `NSAccessibilityCustomAction("Open Voice")`. Right-click and that action enter
  `performVoice`; `OrbVoiceRegistration` is a `gesture`/`press` registration.
  A node-only XCUI census cannot independently inventory the secondary action.
  The new `testCatalogCoverageOrbNativeCustomActionOwnerAndRemount` samples the
  actual AppKit root button/custom-action multiset independently of the registry,
  compares the full panel-scoped XCUI actionable census, and checks hide/remount
  retirement plus real secondary mouse routing before/after remount. Its pure
  comparator has duplicate/missing/extra owner/action/id negative controls.
  This is source implementation awaiting native execution, not qualification;
  owner/name inventory does not claim custom-action selector dispatch proof.
- **hud**: `TalkHUD.update(model:)` consumes `ShellModel.talkState`,
  elapsed and level directly; a DEBUG + isolated UI-testing presentation fixture
  can call the existing `onTalkChange` owner callback without starting capture,
  global hotkeys, runtime or permission requests. The real borderless panel has
  static text and a listening progress indicator, **zero actionable controls**.
  A passive checkpoint needs positive native anchors, explicit zero-action
  enumeration and snapshot agreement, not the interactive helper's nonempty
  requirements. Exercise finite visible states and cancellation/hide lifecycle.
- **sign_out_confirmation**: the new DEBUG-only `CatalogSignOutFixture` implements
  the prerequisite without enrollment: real `HubConnection.start()` identity-load
  failure from an in-memory throwing store, inert link, then synchronous `stop()`
  before MainActor yields. The validated private catalog launch additionally
  requires `--catalog-sign-out-startup-error`; runtime must be stopped and no
  connection may exist. No credentials, Keychain, network or storage mutation.
  `testCatalogCoverageSignOutConfirmationCancelAndReopen` uses actual Settings/Hub
  navigation and Sign out, strict two-button AX/registry census, **Cancel only**,
  full mount retirement, reopen/cancel and unchanged closed fixture counters.
  `testCatalogSignOutFixtureIsNotSelectedByDefault` retains the ordinary launch
  control. Four fixture markers extend the Release exclusion/Debug-positive gate.
  Native Sign out tests passed at b764 as listed above. The new fixture's actual
  Mach-O marker exclusion remains unqualified because that separate step failed.
- **quit_confirmation**: `AppDelegate.quit()` checks `model.state` (not simply
  talkState) before showing its `NSAlert.runModal`. A safe fixture must establish
  the real state prerequisite, not trigger microphone or actual conversation.
  Enumerate the exact alert and its two native buttons, then **Cancel only**.
  Keep `hasUnqualifiedAppModal` snapshot/mutation refusal intact. ADR-0030 permits
  specifically identified OS-owned dialogs outside the semantic tree; do not
  fabricate an app-owned registered window or broadly exclude modal content.

## Other open gates

Per-node role/verb and hierarchy coverage is not established merely by the current
ID-set equality. Full dynamic-state coverage remains required. Product conformance
currently runs only Python-reference actions; it must still drive the same cases
through the native app and its mock, including reads and committed events.
The shared profile/harness owner PR #171 is now merged; inspect fresh main and
coordinate minimal shared workflow edits before integrating those seams. No
shared workflow or harness edit was made by this investigation.

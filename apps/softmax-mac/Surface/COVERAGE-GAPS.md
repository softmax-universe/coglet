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
- **hud**: `testCatalogCoveragePassiveHUDStatesAndHide` now drives the existing
  `TalkHUD.update(model:)` callback through distinct DEBUG-only
  `--catalog-presentation-fixture`, under the existing validated private catalog
  directory. Nonces bind closed, bounded presentation commands; no PTT/machine,
  microphone, runtime, credentials or network. Five real anchored native states
  independently enumerate **zero actionable controls** and compare actual
  `appSnapshot()` CBOR (not synthesized expected snapshots), including meters,
  route/open state, immediate hide and real cancellation/hide timer. The normal
  catalog launch ignores these commands, with a separate negative test.
  The actual native selector and execution remain UNQUALIFIED.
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
- **quit_confirmation**: `testCatalogCoverageQuitOSAlertCancelAndReopen` uses the
  same safe `.thinking` presentation prerequisite (`model.state` derives from
  talkState), then the actual status menu Quit user handler. It independently
  inventories the specifically identified OS alert's two enabled native buttons
  and absence of other actionable roles, presses **Cancel only**, reopens/cancels
  and checks actual app snapshot/process liveness with no semantic quit mounts.
  Native selector/execution remain UNQUALIFIED. `hasUnqualifiedAppModal` snapshot/
  mutation refusal is unchanged; this test does not claim a during-modal wire
  witness. ADR-0030 permits specifically identified OS dialogs outside the tree;
  no app-owned quit window is fabricated or broad modal exemption introduced.

## Other open gates

Per-node role/verb and hierarchy coverage is not established merely by the current
ID-set equality. Full dynamic-state coverage remains required. Product conformance
currently runs only Python-reference actions; it must still drive the same cases
through the native app and its mock, including reads and committed events.
The shared profile/harness owner PR #171 is now merged; inspect fresh main and
coordinate minimal shared workflow edits before integrating those seams. No
shared workflow or harness edit was made by this investigation.

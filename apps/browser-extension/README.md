# Softmax Chromium companion (S4a, not release-qualified)

Manifest V3 source for Chrome, Arc, Brave, Edge and Vivaldi. The native port is
`com.softmax.browser`; only the Chromium-spawned signed SoftmaxBrowserHost may
reach the private app socket. There is no external extension/page message API,
HTTP endpoint, arbitrary JavaScript operation, or consent-waiver argument.

Run the portable named protocol/DOM tests:

    npm ci
    npm test

The tests execute the actual isolated-world executor in jsdom and the actual
bridge with a deterministic Chromium API fixture. They are not signed-browser
integration proof. The test-only use of jsdom's eval loads a fixed local file;
no such evaluator exists in the extension or guest API.

Optional real Chromium API proof (requires the Playwright browser download):

    npx playwright install chromium
    npm run test:chromium

This uses an ephemeral unpacked test extension with a static permission for the
local HTTP fixture only. It exercises real tab grouping, network rules, isolated
world injection, password redaction, real CDP worker termination/restart, and
alarm-driven retry of interrupted cleanup without stranding joined user tabs. It does not
exercise signed Native Messaging, five vendor browsers, or native person consent.

Permission setup requires both an explicit exact origin permission in this
extension's options page and an allowlisted origin in Softmax Settings. Clicking
the toolbar action always means Stop, not start/resume. A new host task.begin
is required after Stop. Navigation events carry a native-generated mailbox scope
only in the private Native Messaging envelope. Each attachment and native turn rotates
that scope; queued commands retain their admission turn and original scope. Mailbox
admission rejects copied old-turn callbacks under the same lock that advances the
turn, and clears queued old-turn navigation. Old-mailbox navigation is dropped
rather than forwarded into a successor. Scope metadata never enters guest CBOR and
cannot grant control or consent. Toolbar Stop remains global and unscoped. This
separates observation-only waiting custody from execution: task-end releases DOM
control and network barriers, retaining metadata-only navigation observation under
an explicitly fresh native scope. Fresh task.begin revalidates policy and physical
tab ownership before resume; Stop, disconnect and interrupted-worker cleanup
revoke waiting observation. The native host provides a capability-authenticated
in-process scheduler endpoint: each task/attempt owns a fresh runtime stream and
opaque lifetime bound to its mailbox/turn; terminal cleanup is acknowledged. This
is not a remote Factory subscription. Do not infer completion from idle or guest
declarations.
Target preparation and sensitive commit stay bound to their original nav_seq,
native begin incarnation, and observation scope across executor awaits. Consent
is never relabeled with the current navigation after a barrier or DOM callback.
Fresh begin stops existing executors, drains outstanding batch, target preparation
and commit invocations, reinstalls network barriers, then resumes. A delayed final
script dispatch cannot execute under a published successor incarnation; resume
also invalidates isolated-world prepared consent independently of navigation.
The isolated executor additionally pins the browser-owned Navigation API entry ID
and a local currententrychange revision to each snapshot. It rejects old refs and
prepared effects across same-URL push/replace, URL ABA, and traversal back to the
original entry, even before the worker receives webNavigation. A snapshot with
an old native nav_seq cannot reset that fence. Effect dispatch fails closed if
Navigation API entry identity is unavailable; the jsdom tests model this API,
while the optional Chromium suite exercises actual history and isolated worlds.
The same physical-effect drain covers ref-free batch steps such as scroll/keys:
Stop revokes and acknowledges immediately, but a successor begin or final cleanup
cannot release executor custody until old invocations settle under Stop.
Raw screenshot data travels only over the private native
port; the app replaces it with an owner-scoped expiring frame handle.

Release qualification and known limitations (distinct from S4a code-merge proofs):

- Chrome pins the canonical publisher draft item's public key in `manifest.json`.
  Its deterministic ID is `cknfnngnbjjibipdknkkbgiknfnjjkep`; Google Chrome's
  verified signing Team ID is `EQHXZ8M8AV`. See the browser identity section in
  [the release runbook](../../docs/releasing-softmax-mac.md#browser-identity).
  The draft has not been submitted or published. Pinning enables native opt-in,
  not store availability or signed-browser acceptance; no sideload is authorized.
  Other vendors remain unconfigured and fail closed pending genuine identities.
- Runtime grant/operation/event routing and turn begin/end are wired: the app
  installs `BrowserSurfaceOwner` on `RuntimeHost.installBrowserSurface`
  and drains the mailbox through `BrowserBridgeAdapter` with post-consent
  `isCurrent`. Multi-catalog app+browser in one SDK session is still unsupported.
  Non-Chrome vendor identities remain nil (fail closed).
- Build and run BrowserBridgeProtocolTests on macOS, and exercise real signed
  Chromium Native Messaging peer checks, five browser paths, consent and Stop.
- MAIN-world intercept.js plus a documentElement batch flag fence delayed
  form.submit / fetch / XHR and dialogs; declarativeNetRequest blocks mutating
  methods on owned tabs except during an authorized commit. Prove this on a
  signed Chromium, not only jsdom.
- drag_at / dismiss_banner / Tab-focus / dialog halt are implemented as host
  DOM heuristics. upload still fails closed (no FileList from a filesystem
  path), and native accept_dialog fails unsupported rather than claiming that
  clearing a diagnostic marker accepted a real browser dialog. Native OS key
  synthesis is not claimed.
- MV3 worker recovery restores bounded cleanup ownership from trusted-context
  storage.session, never consent or authority. The production background finishes
  interrupted tasks before reconnecting, returning joined user tabs and closing
  non-kept scratch tabs even when native task.end was lost. A persisted alarm
  retries cleanup/reconnection after failure; one task's cleanup failure does not
  strand other tasks. A fresh host task.begin is required for subsequent work.
  Browser-session restarts do not restore tab ownership. Write-ahead random
  nonces on extension-owned blank pages cover worker death inside tabs.create/group;
  moved user tabs are never inferred from group titles. browser.open waits for
  tab.status complete before snapshot. Real unpacked Chromium worker termination
  is tested; signed five-vendor qualification remains required.
- Batch errors return `{completed, stop, snapshot}` on the native result wire
  (stop=error|dialog|navigated) instead of dropping partial progress.
- Screenshot capture requires the task tab to be active and Chrome to grant
  captureVisibleTab access (activeTab requires an actual toolbar gesture).
  It refuses even hidden secure fields, frames and uninspectable shadow/custom
  elements. Document/DOM mutation and tab activation/navigation generation checks
  discard raced pixels before the private native route. Real-browser capture
  race/redaction qualification is still required.

Code merge requires the named BrowserBridgeProtocolTests, independent exact-head
approval, green required CI, and the main merge queue. Code merge does not imply
store publication or signed five-browser release qualification; unconfigured vendor
access remains disabled. Unsupported operations above
continue to fail closed, not silently succeed.

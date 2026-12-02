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

Permission setup requires both an explicit exact origin permission in this
extension's options page and an allowlisted origin in Softmax Settings. Clicking
the toolbar action always means Stop, not start/resume. A new host task.begin
is required after Stop. Raw screenshot data travels only over the private native
port; the app replaces it with an owner-scoped expiring frame handle.

Release gates still outstanding:

- Publish to Chrome Web Store / Edge Add-ons, record the real signed extension
  IDs and verified vendor Team IDs in BrowserTrust.release. No fake/dev pins.
- Wire the browser adapter into runtime grant/operation/event routing and turn
  begin/end; current native service alone does not advertise a working capability.
  App now installs `BrowserSurfaceOwner` on `RuntimeHost.installBrowserSurface`
  and drains the mailbox through `BrowserBridgeAdapter` with post-consent
  `isCurrent`. Multi-catalog app+browser in one SDK session is still unsupported.
  Vendor store IDs remain nil (fail closed).
- Build and run BrowserBridgeProtocolTests on macOS, and exercise real signed
  Chromium Native Messaging peer checks, five browser paths, consent and Stop.
- MAIN-world intercept.js plus a documentElement batch flag fence delayed
  form.submit / fetch / XHR and dialogs; declarativeNetRequest blocks mutating
  methods on owned tabs except during an authorized commit. Prove this on a
  signed Chromium, not only jsdom.
- drag_at / dismiss_banner / Tab-focus / dialog halt are implemented as host
  DOM heuristics. upload still fails closed (no FileList from a filesystem
  path). Native OS key synthesis is not claimed.
- MV3 worker-restart still does not resume automation; orphan tabs are left
  visible. browser.open now waits for tab.status complete before snapshot.
- Batch errors return `{completed, stop, snapshot}` on the native result wire
  (stop=error|dialog|navigated) instead of dropping partial progress.
- Screenshot capture currently requires the task tab to be active and refuses
  visible secure fields/iframes instead of returning potentially sensitive pixels.
  Real-browser race/redaction qualification is still required.

The draft must not be merged or described as shipping S4a until these gates,
independent exact-head approval, green CI, and the main merge queue are complete.

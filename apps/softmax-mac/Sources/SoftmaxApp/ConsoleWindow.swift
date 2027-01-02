import AppKit
import Combine
import UniformTypeIdentifiers
import WebKit

/// Serves only the allowlisted `@coglet/observability-ui` runtime files from
/// `Bundle.main/Contents/Resources/observability-ui/` over `softmax-console://app/`.
/// Zero open TCP ports, zero external network access, zero directory traversal.
@MainActor
final class ConsoleSchemeHandler: NSObject, WKURLSchemeHandler {
    static let scheme = "softmax-console"
    static let host = "app"
    private static let allowedAssets: [String: String] = [
        "index.mjs": "text/javascript; charset=utf-8",
        "model.mjs": "text/javascript; charset=utf-8",
        "camera-input.mjs": "text/javascript; charset=utf-8",
        "canvas.mjs": "text/javascript; charset=utf-8",
        "cardtext.mjs": "text/javascript; charset=utf-8",
        "descriptors.mjs": "text/javascript; charset=utf-8",
        "panel.mjs": "text/javascript; charset=utf-8",
        "resize.mjs": "text/javascript; charset=utf-8",
        "routing.mjs": "text/javascript; charset=utf-8",
        "rows.mjs": "text/javascript; charset=utf-8",
        "fleet.mjs": "text/javascript; charset=utf-8",
        "fleetbar.mjs": "text/javascript; charset=utf-8",
        "table.mjs": "text/javascript; charset=utf-8",
        "styles.css": "text/css; charset=utf-8",
    ]
    static let csp = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'none'; connect-src 'none'; frame-ancestors 'none'; base-uri 'none'"

    private static let indexHTML = """
    <!doctype html>
    <html lang="en">
    <head>
      <meta charset="utf-8">
      <meta http-equiv="Content-Security-Policy" content="\(csp)">
      <title>Softmax Console</title>
      <link rel="stylesheet" href="./styles.css">
      <style>
        html, body, #app { margin: 0; width: 100%; height: 100%; overflow: hidden; background: #080d11; }
        @media (prefers-color-scheme: light) { html, body, #app { background: #f3f6f9; } }
        #host-controls { display: flex; gap: 6px; }
        #host-controls button { font: 11px ui-monospace, Menlo, monospace; color: var(--ink-soft); background: var(--bg-elev); border: 1px solid var(--line); border-radius: 5px; padding: 4px 8px; cursor: pointer; }
        #host-controls button:hover { border-color: var(--mint); color: var(--ink); }
      </style>
    </head>
    <body>
      <div id="app"></div>
      <div id="host-controls">
        <button id="import-btn" type="button">Import JSON</button>
        <button id="live-btn" type="button" hidden>Live Softmax</button>
        <button id="signin-btn" type="button" hidden>Sign in to the cloud</button>
        <input id="import-file" type="file" accept=".json,application/json" hidden>
      </div>
      <script type="module" src="./host.mjs"></script>
    </body>
    </html>
    """

    private static let hostMJS = """
    import { createObservabilityUI } from './index.mjs';
    // Memory inspection exists only when the native `softmaxInspect` handler is present.
    // The host re-validates every query and returns a bounded array or a generic failure.
    const inspect = window.webkit?.messageHandlers?.softmaxInspect;
    // Operator callbacks exist only when the host bridge is present. Every request is
    // re-validated natively; the page never learns why a request was refused.
    const bridge = window.webkit?.messageHandlers?.softmaxOperator;
    const cohort = window.webkit?.messageHandlers?.softmaxCohort;
    // The page's storage is gone when Softmax quits, so the host keeps the layout choices: they are
    // put back before the UI reads them, and each change is passed on. The host picks what it keeps.
    const layout = window.webkit?.messageHandlers?.softmaxLayout;
    if (layout) {
      try {
        const kept = await layout.postMessage({ kind: 'load' });
        for (const [key, value] of Object.entries(kept)) localStorage.setItem(key, value);
      } catch { /* the UI then starts with its first choices */ }
      const { setItem, removeItem } = Storage.prototype;
      const save = (store, key, value) => {
        if (store === localStorage) layout.postMessage({ kind: 'save', key, value }).catch(() => {});
      };
      // On the prototype: a property set on `localStorage` itself would be stored as an item.
      Storage.prototype.setItem = function (key, value) {
        setItem.call(this, key, value);
        save(this, String(key), String(value));
      };
      Storage.prototype.removeItem = function (key) {
        removeItem.call(this, key);
        save(this, String(key), null);
      };
    }
    const post = async (message) => {
      let result;
      try { result = await bridge.postMessage(message); } catch { throw new Error('operator request failed'); }
      if (result !== 'ok') throw new Error('operator request failed');
    };
    const options = {
      brand: 'Softmax', allowFreeformEvents: false, overview: true,
      toolbar: document.getElementById('host-controls'),
    };
    let importedMode = false;
    let lastLive = null;
    const actions = {};
    if (bridge) {
      actions.onSendEvent = (address, eventType, payload) => post({ kind: 'sendEvent', address, eventType, payload });
      actions.onJoinSession = (address, sessionId) => post({ kind: 'joinSession', address, sessionId });
    }
    if (inspect) {
      actions.onQueryMemories = async (address, query) => {
        // Imported JSON is untrusted data: never let it drive a live memory query.
        // Queries are bound to the runtime generation: `queryBinding`, or the scope of a snapshot without one.
        const binding = lastLive?.queryBinding ?? lastLive?.scope;
        if (importedMode || typeof binding !== 'string') throw new Error('memory query failed');
        try { return await inspect.postMessage({ kind: 'queryMemories', address, query: String(query ?? ''), scope: binding }); }
        catch { throw new Error('memory query failed'); }
      };
    }
    const app = document.getElementById('app');
    const ui = createObservabilityUI(app, options);
    // Which actions the native side can carry out, as said with its last push. The panel looks at
    // `options` each time it draws, so a callback is there only while its action can work, and never
    // for a file.
    let granted;
    let offered = Object.keys(options).join();
    const offer = () => {
      for (const [name, action] of Object.entries(actions)) {
        if (!importedMode && granted?.[name] === true) options[name] = action; else delete options[name];
      }
      const now = Object.keys(options).join();
      // An update that changes no node leaves the panel as it is: close it, so no old control stays.
      if (now !== offered) { offered = now; ui.clearSelection(); }
    };
    // The pause button reads `Live`, so it is hidden while a file is on the page. A paused page holds
    // back updates, the file among them, so it is resumed first.
    const markFile = (isFile) => {
      const pause = app.querySelector('.obs-topbar > button[aria-pressed]');
      if (!pause) return;
      if (isFile && pause.getAttribute('aria-pressed') === 'false') pause.click();
      pause.hidden = isFile;
    };
    const showLive = () => { markFile(false); ui.update(lastLive); };
    const importBtn = document.getElementById('import-btn');
    const liveBtn = document.getElementById('live-btn');
    const importFile = document.getElementById('import-file');
    const signInBtn = document.getElementById('signin-btn');
    const showSignIn = () => { signInBtn.hidden = importedMode || lastLive?.cloudSignIn !== true; };

    window.__softmaxConsoleUpdate = (snapshot, grants) => {
      const newGeneration = !!lastLive && lastLive.queryBinding !== snapshot?.queryBinding;
      lastLive = snapshot;
      granted = grants;
      offer();
      if (!importedMode) {
        // Nothing answered under an earlier runtime generation stays, paused or not. The selection does.
        if (newGeneration) ui.dropAnswers();
        showLive();
      }
      showSignIn();
    };
    signInBtn.addEventListener('click', () => { cohort?.postMessage({ kind: 'signIn' }).catch(() => {}); });

    importBtn.addEventListener('click', () => importFile.click());
    liveBtn.addEventListener('click', () => {
      importedMode = false;
      liveBtn.hidden = true;
      offer();
      if (lastLive) showLive();
      showSignIn();
    });
    // `problem` says why there is no data, in place of what the page says about `null`.
    const showFile = (data, problem) => {
      importedMode = true;
      liveBtn.hidden = false;
      offer();
      markFile(true);
      ui.update(data);
      const banner = problem && app.querySelector('.obs-error-banner');
      if (banner) banner.textContent = problem;
    };
    importFile.addEventListener('change', async () => {
      const file = importFile.files?.[0];
      importFile.value = '';
      if (!file) return;
      signInBtn.hidden = true;
      if (file.size > 2 * 1024 * 1024) { showFile(null, 'The file is over 2 MiB'); return; }
      let parsed;
      try { parsed = JSON.parse(await file.text()); }
      catch (err) { showFile(null, err instanceof SyntaxError ? 'The file is not JSON' : 'The file could not be read'); return; }
      showFile(parsed);
    });
    // Softmax sends the first snapshot only now: one sent before this module ran is lost.
    cohort?.postMessage({ kind: 'ready' }).catch(() => {});
    """

    func webView(_ webView: WKWebView, start urlSchemeTask: any WKURLSchemeTask) {
        guard let url = urlSchemeTask.request.url,
              url.scheme == Self.scheme,
              url.host == Self.host else {
            fail(urlSchemeTask, status: 403)
            return
        }
        let name = url.path.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        if name.isEmpty || name == "index.html" {
            respond(urlSchemeTask, url: url, mime: "text/html; charset=utf-8", data: Data(Self.indexHTML.utf8))
            return
        }
        if name == "host.mjs" {
            respond(urlSchemeTask, url: url, mime: "text/javascript; charset=utf-8", data: Data(Self.hostMJS.utf8))
            return
        }
        guard let mime = Self.allowedAssets[name],
              let base = Bundle.main.resourceURL?.appendingPathComponent("observability-ui", isDirectory: true),
              let data = try? Data(contentsOf: base.appendingPathComponent(name)) else {
            fail(urlSchemeTask, status: 404)
            return
        }
        respond(urlSchemeTask, url: url, mime: mime, data: data)
    }

    func webView(_ webView: WKWebView, stop urlSchemeTask: any WKURLSchemeTask) {}

    private func respond(_ task: any WKURLSchemeTask, url: URL, mime: String, data: Data) {
        let headers = [
            "Content-Type": mime,
            "Content-Security-Policy": Self.csp,
            "Cache-Control": "no-store",
        ]
        guard let response = HTTPURLResponse(url: url, statusCode: 200, httpVersion: "HTTP/1.1", headerFields: headers) else {
            fail(task, status: 500)
            return
        }
        task.didReceive(response)
        task.didReceive(data)
        task.didFinish()
    }

    private func fail(_ task: any WKURLSchemeTask, status: Int) {
        let url = task.request.url ?? URL(string: "\(Self.scheme)://\(Self.host)/")!
        if let response = HTTPURLResponse(url: url, statusCode: status, httpVersion: "HTTP/1.1", headerFields: nil) {
            task.didReceive(response)
        }
        task.didFinish()
    }
}

/// `WKUserContentController` retains its handlers; forward weakly so the window can deallocate.
@MainActor
final class WeakScriptMessageHandler: NSObject, WKScriptMessageHandlerWithReply {
    private weak var target: (any WKScriptMessageHandlerWithReply)?
    init(_ target: any WKScriptMessageHandlerWithReply) { self.target = target }
    func userContentController(_ userContentController: WKUserContentController,
                               didReceive message: WKScriptMessage,
                               replyHandler: @escaping @MainActor @Sendable (Any?, String?) -> Void) {
        guard let target else { replyHandler(nil, ConsoleOperatorFailure.unavailable.rawValue); return }
        target.userContentController(userContentController, didReceive: message, replyHandler: replyHandler)
    }
}

/// The Console's web view: Cmd = or Cmd +, Cmd - and Cmd 0 change the text size, which is kept.
/// The view takes these keys itself, so they need no menu item.
final class ConsoleWebView: WKWebView {
    static let zoomSteps: [CGFloat] = [0.8, 0.9, 1, 1.1, 1.25, 1.5]
    static let zoomDefaultsKey = "consoleZoom"
    /// Nil keeps nothing.
    private let defaults: UserDefaults?

    init(frame: NSRect, configuration: WKWebViewConfiguration, defaults: UserDefaults?) {
        self.defaults = defaults
        super.init(frame: frame, configuration: configuration)
        // Anything but one of the steps, such as no value at all, leaves the page at 100%.
        let kept = CGFloat(defaults?.double(forKey: Self.zoomDefaultsKey) ?? 0)
        if Self.zoomSteps.contains(kept) { pageZoom = kept }
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        // Shift is free: "+" needs it on many keyboards.
        guard event.type == .keyDown,
              event.modifierFlags.intersection([.command, .control, .option]) == .command else {
            return super.performKeyEquivalent(with: event)
        }
        let zoom: CGFloat?
        switch event.charactersIgnoringModifiers {
        case "=", "+": zoom = Self.zoomSteps.first { $0 > pageZoom + 0.001 }
        case "-": zoom = Self.zoomSteps.last { $0 < pageZoom - 0.001 }
        case "0": zoom = 1
        default: return super.performKeyEquivalent(with: event)
        }
        // At a limit there is no next step: the key is still taken.
        if let zoom {
            pageZoom = zoom
            defaults?.set(Double(zoom), forKey: Self.zoomDefaultsKey)
        }
        return true
    }
}

/// Native macOS window hosting `@coglet/observability-ui` over `WKURLSchemeHandler`.
@MainActor
final class ConsoleWindowController: NSObject, NSWindowDelegate, WKNavigationDelegate, WKUIDelegate, WKScriptMessageHandlerWithReply {
    private let model: ShellModel
    private let onVisibilityChanged: () -> Void
    private(set) var window: NSWindow?
    /// Where the layout choices, the text size and the window frame are kept. Set before the first
    /// `show()`; a testing shell keeps none of them.
    lazy var layoutStore: ConsoleLayoutStore = ConsoleLayoutStore(defaults: self.model.testing ? nil : UserDefaults.standard)
    lazy var frameAutosaveName: String? = self.model.testing ? nil : "softmax.console"
    private var webView: WKWebView?
    /// The page said that it can take snapshots. `didFinish` can come before its modules have run.
    private(set) var isPageReady = false
    private(set) var lastPushed: String?
    /// The content process died and the page has not been loaded again yet.
    private var isPageDead = false
    /// One reload for each `show()`, so a process that dies again at once cannot loop.
    private var mayReload = true
    private var observation: AnyCancellable?
    /// Lasts as long as the window, so that a theme chosen while it is closed is there on reopen.
    private var appearanceObservation: AnyCancellable?
    /// The coglets outside this app's runtime. Read only while the Console is on screen.
    private let cohortReader: ConsoleCohortReader
    private var signInObservation: AnyCancellable?
    /// Host-owned inspectable nodes. Empty by default: inspection fails closed.
    var inspectionAuthority: ConsoleInspectionAuthority = .none {
        didSet { if inspectionAuthority != oldValue { refreshPatchHistory(); pushSnapshot() } }
    }
    /// Installed only by an owner that really holds ADR-0047/0048 read authority.
    weak var inspectionProvider: (any ConsoleInspectionProvider)? {
        didSet { refreshPatchHistory(); pushSnapshot() }
    }
    /// Patch history already fetched under the provider's own authority, by node address.
    private var patchHistory: [String: [ConsolePatchRecord]] = [:]
    private var patchRefresh: Task<Void, Never>?
    /// Runtime generation the cached `patchHistory` was fetched under.
    private var patchHistoryScope: String?

    /// Host-owned grants the page may act on. Empty by default: operator actions fail closed.
    var operatorAuthority: ConsoleOperatorAuthority = .none {
        didSet { if operatorAuthority != oldValue { pushSnapshot() } }
    }
    /// Installed by the owner that can really deliver events / join sessions.
    weak var operatorDispatcher: (any ConsoleOperatorDispatcher)? {
        didSet { pushSnapshot() }
    }

    /// Which actions the page may offer, under the names of its callbacks: each needs a grant and
    /// the owner that carries it out. The bridges still check every request.
    var offeredActionsJSON: String {
        let operators = operatorDispatcher == nil ? [] : Array(operatorAuthority.nodes.values)
        let inspectable = inspectionProvider == nil ? [] : Array(inspectionAuthority.nodes.values)
        let send = operators.contains { !$0.eventTypes.isEmpty }
        let join = operators.contains { !$0.sessionIDs.isEmpty }
        let query = inspectable.contains { $0.memoryQuery }
        return "{\"onJoinSession\":\(join),\"onQueryMemories\":\(query),\"onSendEvent\":\(send)}"
    }

    init(model: ShellModel, onVisibilityChanged: @escaping () -> Void) {
        self.model = model
        self.onVisibilityChanged = onVisibilityChanged
        self.cohortReader = ConsoleCohortReader(signInSession: model.softmaxSignIn)
        super.init()
        self.signInObservation = model.softmaxSignIn.$signedIn.dropFirst().sink { [weak self] _ in
            self?.cohortReader.refreshCloudNow()
        }
    }

    /// The appearance for the Theme setting. `nil` makes the window, and so the page's
    /// `prefers-color-scheme`, follow macOS.
    static func windowAppearanceName(for setting: String?) -> NSAppearance.Name? {
        switch setting {
        case "Light": .aqua
        case "Dark": .darkAqua
        default: nil
        }
    }

    private func syncAppearance() {
        guard let window else { return }
        let name = Self.windowAppearanceName(for: UserDefaults.standard.string(forKey: "appearance"))
        // This runs on every change of the defaults, and setting an appearance redraws the window.
        if window.appearance?.name != name { window.appearance = name.flatMap { NSAppearance(named: $0) } }
    }

    /// The page's `--bg` in each theme.
    private static let windowBackground = NSColor(name: nil) { @Sendable appearance in
        appearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua
            ? NSColor(red: 0.031, green: 0.051, blue: 0.067, alpha: 1.0)
            : NSColor(red: 0.953, green: 0.965, blue: 0.976, alpha: 1.0)
    }

    /// Origin gate: only the main frame of our own scheme/host may use the bridge.
    static func isTrustedOrigin(isMainFrame: Bool, scheme: String, host: String?) -> Bool {
        isMainFrame && scheme == ConsoleSchemeHandler.scheme && host == ConsoleSchemeHandler.host
    }

    static func isTrustedInspectionOrigin(isMainFrame: Bool, scheme: String, host: String?) -> Bool {
        isTrustedOrigin(isMainFrame: isMainFrame, scheme: scheme, host: host)
    }

    func userContentController(_ userContentController: WKUserContentController,
                               didReceive message: WKScriptMessage,
                               replyHandler: @escaping @MainActor @Sendable (Any?, String?) -> Void) {
        let origin = message.frameInfo.securityOrigin
        switch message.name {
        case ConsoleInspectionBridge.handlerName:
            handleInspectionMessage(message, origin: origin, replyHandler: replyHandler)
        case ConsoleOperatorBridge.handlerName:
            handleOperatorMessage(message, origin: origin, replyHandler: replyHandler)
        case ConsoleCohortReader.handlerName:
            handleCohortMessage(message, origin: origin, replyHandler: replyHandler)
        case ConsoleLayoutStore.handlerName:
            handleLayoutMessage(message, origin: origin, replyHandler: replyHandler)
        default:
            replyHandler(nil, ConsoleOperatorFailure.unauthorized.rawValue)
        }
    }

    private func handleInspectionMessage(_ message: WKScriptMessage, origin: WKSecurityOrigin,
                                         replyHandler: @escaping @MainActor @Sendable (Any?, String?) -> Void) {
        guard Self.isTrustedInspectionOrigin(isMainFrame: message.frameInfo.isMainFrame,
                                             scheme: origin.protocol, host: origin.host) else {
            replyHandler(nil, ConsoleInspectionFailure.unauthorized.rawValue)
            return
        }
        // A hidden Console answers nothing, whatever the page posts.
        guard window?.isVisible == true else {
            replyHandler(nil, ConsoleInspectionFailure.unavailable.rawValue)
            return
        }
        let authority = inspectionAuthority
        let provider = inspectionProvider
        let scope = ConsoleSnapshotBuilder.queryBinding(model: model)
        let body = message.body
        Task { @MainActor [weak self] in
            let result = await ConsoleInspectionBridge.handle(body: body, authority: authority,
                                                              provider: provider, currentScope: scope)
            // ADR-0048: authority is rechecked at publication, not just at request time. The
            // Console may have closed, the authority/provider/generation may have changed
            // while the provider was awaited; nothing computed under the old state is published.
            guard let self, self.isReplyStillAuthorized(authority: authority, provider: provider, scope: scope) else {
                replyHandler(nil, ConsoleInspectionFailure.unavailable.rawValue)
                return
            }
            switch result {
            case .success(let records): replyHandler(records, nil)
            case .failure(let failure): replyHandler(nil, failure.rawValue)
            }
        }
    }

    /// Publication-time recheck shared by every reply path.
    func isReplyStillAuthorized(authority: ConsoleInspectionAuthority,
                                provider: (any ConsoleInspectionProvider)?, scope: String) -> Bool {
        Self.replyStillAuthorized(
            windowVisible: window?.isVisible == true,
            capturedAuthority: authority, currentAuthority: inspectionAuthority,
            capturedProvider: provider, currentProvider: inspectionProvider,
            capturedScope: scope, currentScope: ConsoleSnapshotBuilder.queryBinding(model: model))
    }

    /// Pure decision so the recheck is unit-testable without a live WKWebView.
    static func replyStillAuthorized(windowVisible: Bool,
                                     capturedAuthority: ConsoleInspectionAuthority,
                                     currentAuthority: ConsoleInspectionAuthority,
                                     capturedProvider: (any ConsoleInspectionProvider)?,
                                     currentProvider: (any ConsoleInspectionProvider)?,
                                     capturedScope: String, currentScope: String) -> Bool {
        guard windowVisible, capturedAuthority == currentAuthority,
              capturedScope == currentScope,
              let capturedProvider, let currentProvider, capturedProvider === currentProvider else { return false }
        return true
    }

    /// Re-fetch patch history for inspectable nodes. Runs only on authority/provider
    /// changes and when the Console is shown, never on the 500 ms snapshot poll.
    private func refreshPatchHistory() {
        patchRefresh?.cancel()
        patchRefresh = nil
        let authority = inspectionAuthority
        guard let provider = inspectionProvider else {
            if !patchHistory.isEmpty { patchHistory = [:]; pushSnapshot() }
            return
        }
        let addresses = authority.nodes.filter { $0.value.patchHistory }.keys.sorted()
        let fetchedScope = ConsoleSnapshotBuilder.queryBinding(model: model)
        patchRefresh = Task { @MainActor [weak self] in
            var fetched: [String: [ConsolePatchRecord]] = [:]
            for address in addresses {
                if Task.isCancelled { return }
                // A refusal or error shows as an empty history, never as stale bytes.
                fetched[address] = (try? await provider.patchHistory(address: address)) ?? []
            }
            guard !Task.isCancelled, let self, self.inspectionAuthority == authority,
                  self.inspectionProvider === provider, self.window?.isVisible == true,
                  ConsoleSnapshotBuilder.queryBinding(model: self.model) == fetchedScope else { return }
            self.patchHistory = fetched
            self.patchHistoryScope = fetchedScope
            self.pushSnapshot()
        }
    }

    private func handleOperatorMessage(_ message: WKScriptMessage, origin: WKSecurityOrigin,
                                       replyHandler: @escaping @MainActor @Sendable (Any?, String?) -> Void) {
        guard Self.isTrustedOrigin(isMainFrame: message.frameInfo.isMainFrame, scheme: origin.protocol, host: origin.host) else {
            replyHandler(nil, ConsoleOperatorFailure.unauthorized.rawValue)
            return
        }
        guard acceptsOperatorRequests else {
            replyHandler(nil, ConsoleOperatorFailure.unavailable.rawValue)
            return
        }
        let authority = operatorAuthority
        let dispatcher = operatorDispatcher
        let body = message.body
        // `body` is already a plain-value copy of the JSON message; everything runs on the main actor.
        Task { @MainActor in
            let failure = await ConsoleOperatorBridge.handle(body: body, authority: authority, dispatcher: dispatcher)
            if let failure { replyHandler(nil, failure.rawValue) } else { replyHandler("ok", nil) }
        }
    }

    private func handleCohortMessage(_ message: WKScriptMessage, origin: WKSecurityOrigin,
                                     replyHandler: @escaping @MainActor @Sendable (Any?, String?) -> Void) {
        guard Self.isTrustedOrigin(isMainFrame: message.frameInfo.isMainFrame, scheme: origin.protocol, host: origin.host) else {
            replyHandler(nil, ConsoleOperatorFailure.unauthorized.rawValue)
            return
        }
        switch (message.body as? [String: Any])?["kind"] as? String {
        case "ready":
            isPageReady = true
            lastPushed = nil
            pushSnapshot()
        case "signIn" where window?.isVisible == true:
            cohortReader.signIn()
        default:
            replyHandler(nil, ConsoleOperatorFailure.malformed.rawValue)
            return
        }
        replyHandler("ok", nil)
    }

    /// Answered also while hidden: the page asks for its choices as it loads.
    private func handleLayoutMessage(_ message: WKScriptMessage, origin: WKSecurityOrigin,
                                     replyHandler: @escaping @MainActor @Sendable (Any?, String?) -> Void) {
        guard Self.isTrustedOrigin(isMainFrame: message.frameInfo.isMainFrame, scheme: origin.protocol, host: origin.host) else {
            replyHandler(nil, ConsoleOperatorFailure.unauthorized.rawValue)
            return
        }
        guard let reply = layoutStore.handle(message.body) else {
            replyHandler(nil, ConsoleOperatorFailure.malformed.rawValue)
            return
        }
        replyHandler(reply, nil)
    }

    func show() {
        let win = ensureWindow()
        SoftmaxWindowExclusionRegistry.shared.register(win)
        startObserving()
        win.makeKeyAndOrderFront(nil)
        onVisibilityChanged()
        mayReload = true
        reloadDeadPage()
        startReadingCohort()
        pushSnapshot()
        refreshPatchHistory()
    }

    private func startReadingCohort() {
        guard !model.testing else { return }
        cohortReader.changed = { [weak self] in
            guard let self else { return }
            model.projectNames.note(cohortReader.cohort)
            pushSnapshot()
        }
        cohortReader.start(hubRoot: { [weak self] in self?.model.localHubSupervisor?.root },
                           hubPID: { [weak self] in self?.model.localHubSupervisor?.pid },
                           isWatched: { [weak self] in self?.window?.isVisible == true })
    }

    private func ensureWindow() -> NSWindow {
        if let window { return window }
        let config = WKWebViewConfiguration()
        config.setURLSchemeHandler(ConsoleSchemeHandler(), forURLScheme: ConsoleSchemeHandler.scheme)
        config.websiteDataStore = .nonPersistent()
        config.userContentController.addScriptMessageHandler(WeakScriptMessageHandler(self), contentWorld: .page,
                                                              name: ConsoleInspectionBridge.handlerName)
        config.userContentController.addScriptMessageHandler(WeakScriptMessageHandler(self), contentWorld: .page,
                                                              name: ConsoleOperatorBridge.handlerName)
        config.userContentController.addScriptMessageHandler(WeakScriptMessageHandler(self), contentWorld: .page,
                                                              name: ConsoleCohortReader.handlerName)
        config.userContentController.addScriptMessageHandler(WeakScriptMessageHandler(self), contentWorld: .page,
                                                              name: ConsoleLayoutStore.handlerName)

        let wv = ConsoleWebView(frame: NSRect(x: 0, y: 0, width: 1280, height: 820), configuration: config,
                                defaults: layoutStore.defaults)
        wv.navigationDelegate = self
        wv.uiDelegate = self
        wv.setValue(false, forKey: "drawsBackground")

        let win = ConsoleWindow(
            contentRect: NSRect(x: 0, y: 0, width: 1280, height: 820),
            styleMask: [.titled, .closable, .miniaturizable, .resizable],
            backing: .buffered,
            defer: false
        )
        win.title = "Softmax Console"
        win.identifier = NSUserInterfaceItemIdentifier("softmax.console")
        win.isReleasedWhenClosed = false
        win.contentMinSize = NSSize(width: 760, height: 520)
        win.backgroundColor = Self.windowBackground
        win.contentView = wv
        win.delegate = self
        if let name = frameAutosaveName {
            if !win.setFrameUsingName(name) { win.center() }
            win.setFrameAutosaveName(name)
        } else {
            win.center()
        }

        self.webView = wv
        self.window = win
        syncAppearance()
        appearanceObservation = NotificationCenter.default
            .publisher(for: UserDefaults.didChangeNotification)
            .receive(on: RunLoop.main)
            .sink { [weak self] _ in self?.syncAppearance() }
        loadPage(in: wv)
        return win
    }

    private func loadPage(in webView: WKWebView) {
        if let entry = URL(string: "\(ConsoleSchemeHandler.scheme)://\(ConsoleSchemeHandler.host)/index.html") {
            webView.load(URLRequest(url: entry))
        }
    }

    /// The window and its web view outlive a close, so nothing else would ever load the page again.
    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        isPageReady = false
        lastPushed = nil
        isPageDead = true
        reloadDeadPage()
    }

    private func reloadDeadPage() {
        guard isPageDead, mayReload, let webView else { return }
        isPageDead = false
        mayReload = false
        loadPage(in: webView)
    }

    private func startObserving() {
        guard observation == nil else { return }
        // Nothing reaches a hidden app, so it is sent the current state as it comes back.
        let unhidden = NotificationCenter.default.publisher(for: NSApplication.didUnhideNotification).map { _ in () }
        // Event ages and dates move with the clock alone. An unchanged snapshot is not pushed.
        let everyMinute = Timer.publish(every: 60, on: .main, in: .common).autoconnect().map { _ in () }
        observation = model.objectWillChange
            .merge(with: model.runtime.objectWillChange, model.mcpSettings.objectWillChange)
            .throttle(for: .milliseconds(500), scheduler: RunLoop.main, latest: true)
            .merge(with: unhidden, everyMinute)
            .sink { [weak self] _ in self?.pushSnapshot() }
    }

    /// What changed while the window was minimized was not sent.
    func windowDidDeminiaturize(_ notification: Notification) { pushSnapshot() }

    private func pushSnapshot() {
        // `inspectionProvider` is weak: if the owner went away, `didSet` never fires. Drop any
        // cached private history here instead of projecting it without a live authority holder.
        if inspectionProvider == nil, !patchHistory.isEmpty {
            patchRefresh?.cancel()
            patchRefresh = nil
            patchHistory = [:]
            patchHistoryScope = nil
        } else if let cached = patchHistoryScope, cached != ConsoleSnapshotBuilder.queryBinding(model: model) {
            // History fetched under an older runtime generation is not projected under a newer one.
            patchHistory = [:]
            patchHistoryScope = nil
            refreshPatchHistory()
        }
        guard isPageReady, let webView, window?.isVisible == true,
              let json = ConsoleSnapshotBuilder.jsonString(model: model, authority: operatorAuthority,
                                                           inspection: inspectionAuthority,
                                                           patches: patchHistory,
                                                           cohort: cohortReader.cohort) else { return }
        let update = "\(json), \(offeredActionsJSON)"
        guard update != lastPushed else { return }
        lastPushed = update
        webView.evaluateJavaScript("window.__softmaxConsoleUpdate && window.__softmaxConsoleUpdate(\(update));")
    }

    func windowWillClose(_ notification: Notification) {
        observation?.cancel()
        observation = nil
        cohortReader.stop()
        lastPushed = nil
        // Closing the Console drops fetched private history; it is re-fetched on show().
        patchRefresh?.cancel()
        patchRefresh = nil
        patchHistory = [:]
        patchHistoryScope = nil
        guard let closing = notification.object as? NSWindow, closing === window else { return }
        SoftmaxWindowExclusionRegistry.shared.unregister(closing)

        Task { @MainActor [weak self, weak closing] in
            guard let closing, !closing.isVisible else { return }
            self?.onVisibilityChanged()
        }
    }

    /// A hidden Console accepts no operator requests, whatever the page posts.
    private var acceptsOperatorRequests: Bool { window?.isVisible == true }

    func webView(_ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction,
                 decisionHandler: @escaping @MainActor @Sendable (WKNavigationActionPolicy) -> Void) {
        decisionHandler(Self.navigationPolicy(for: navigationAction.request.url))
    }

    static func navigationPolicy(for url: URL?) -> WKNavigationActionPolicy {
        url?.scheme == ConsoleSchemeHandler.scheme && url?.host == ConsoleSchemeHandler.host ? .allow : .cancel
    }

    func webView(_ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration,
                 for navigationAction: WKNavigationAction, windowFeatures: WKWindowFeatures) -> WKWebView? {
        nil
    }

    func webView(_ webView: WKWebView, runOpenPanelWith parameters: WKOpenPanelParameters,
                 initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping @MainActor @Sendable ([URL]?) -> Void) {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        panel.allowedContentTypes = [.json]
        panel.begin { response in
            completionHandler(response == .OK ? panel.urls : nil)
        }
    }
}

/// The Console's window: Cmd+M minimizes it and Cmd+H hides Softmax. The window takes these keys
/// itself, ahead of the page, so they need no menu item.
private final class ConsoleWindow: NSWindow {
    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        guard event.type == .keyDown,
              event.modifierFlags.intersection([.command, .shift, .control, .option]) == .command else {
            return super.performKeyEquivalent(with: event)
        }
        switch event.charactersIgnoringModifiers?.lowercased() { // Caps Lock
        case "m": performMiniaturize(nil)
        case "h": NSApp.hide(nil)
        default: return super.performKeyEquivalent(with: event)
        }
        return true
    }
}

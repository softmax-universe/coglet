import AppKit
import SwiftUI
import WebKit
import SoftmaxCore

/// Each instance has a private ephemeral store and an opaque-origin, script-only sandbox frame.
/// No caller HTML is inserted into the privileged parent document.
@MainActor final class LiveUISession: NSObject, ObservableObject, WKScriptMessageHandler, WKNavigationDelegate, WKUIDelegate {
    enum Phase: Equatable { case loading, ready, failed, closed }
    @Published private(set) var phase: Phase = .loading
    @Published private(set) var webView: WKWebView?
    typealias CompileRules = (@escaping @MainActor (WKContentRuleList?) -> Void) -> Void
    private let compileRules: CompileRules
    private var attempt = UUID()
    private(set) var navigation: WKNavigation?
    private var readinessTimeout: Task<Void, Never>?
    private(set) var receivedMessageCount = 0
    private static let bridgeWorld = WKContentWorld.world(name: "SoftmaxLiveUIBridge")
    private var state: DisplayUIState
    private var handler: (@MainActor (DisplayUIEvent) -> Void)?
    private var ready = false
    private var closed = false
    private var started = false
    private var tokens = 20
    private var tokenTime = ProcessInfo.processInfo.systemUptime
    private let ui: DisplayLiveUI
    init(ui: DisplayLiveUI, compileRules: CompileRules? = nil) {
        self.ui = ui; state = ui.state
        self.compileRules = compileRules ?? { completion in
            WKContentRuleListStore.default().compileContentRuleList(forIdentifier: "softmax-live-ui-deny-network",
                encodedContentRuleList: #"[{"trigger":{"url-filter":".*"},"action":{"type":"block"}},{"trigger":{"url-filter":"^data:image/","resource-type":["image"]},"action":{"type":"ignore-previous-rules"}}]"#) { rules, _ in
                Task { @MainActor in completion(rules) }
            }
        }
        super.init()
    }

    func configure(_ handler: @escaping @MainActor (DisplayUIEvent) -> Void) { if !closed { self.handler = handler } }
    func update(_ state: DisplayUIState) -> Bool {
        guard !closed else { return false }
        self.state = state
        sendState()
        return true
    }
    private func sendState() {
        guard ready, !closed else { return }
        webView?.callAsyncJavaScript("window.sendState(JSON.parse(value))", arguments: ["value": state.json],
                                    in: nil, in: Self.bridgeWorld, completionHandler: nil)
    }
    func makeWebView() -> WKWebView {
        if let webView { return webView }
        // Representable callbacks after close must not resurrect the session or its bridge.
        guard !closed else {
            let inert = WKWebViewConfiguration()
            inert.websiteDataStore = .nonPersistent()
            inert.defaultWebpagePreferences.isLockdownModeEnabled = true
            inert.defaultWebpagePreferences.allowsContentJavaScript = false
            return WKWebView(frame: .zero, configuration: inert)
        }
        let currentAttempt = attempt
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        // WebKit disables PeerConnection at the page/process boundary in Lockdown Mode,
        // including initial about:blank realms created synchronously by caller script.
        // Global constructor overrides and document CSP cannot enforce this denial.
        config.defaultWebpagePreferences.isLockdownModeEnabled = true
        config.preferences.javaScriptCanOpenWindowsAutomatically = false
        config.mediaTypesRequiringUserActionForPlayback = .all
        // Only this isolated world can access the native handler. Caller page-world
        // scripts (including subframes and fresh realms) cannot address it.
        config.userContentController.add(self, contentWorld: Self.bridgeWorld, name: "liveUI")
        config.userContentController.addUserScript(WKUserScript(source: Self.relayScript,
            injectionTime: .atDocumentStart, forMainFrameOnly: true, in: Self.bridgeWorld))
        let view = WKWebView(frame: .zero, configuration: config)
        view.navigationDelegate = self; view.uiDelegate = self
        view.setAccessibilityLabel("Interactive UI — offline sandbox")
        webView = view
        // Never load an unfiltered fallback. Every retry recompiles before admitting HTML.
        compileRules { [weak self, weak view] rules in
            guard let self, let view, self.isCurrent(view), self.attempt == currentAttempt,
                  self.phase == .loading, !self.started else { return }
            guard let rules else { self.fail(view); return }
            view.configuration.userContentController.add(rules)
            self.started = true
            self.navigation = view.loadHTMLString(Self.document(self.ui.html), baseURL: nil)
        }
        readinessTimeout = Task { [weak self, weak view] in
            try? await Task.sleep(nanoseconds: 15_000_000_000)
            guard !Task.isCancelled, let self, let view, self.attempt == currentAttempt,
                  self.phase == .loading else { return }
            self.fail(view)
        }
        return view
    }
    private func isCurrent(_ view: WKWebView) -> Bool {
        !closed && webView === view && phase != .failed
    }

    private func detachWebView() {
        readinessTimeout?.cancel(); readinessTimeout = nil
        webView?.stopLoading()
        webView?.configuration.userContentController.removeScriptMessageHandler(forName: "liveUI", contentWorld: Self.bridgeWorld)
        webView?.configuration.userContentController.removeAllUserScripts()
        webView?.navigationDelegate = nil; webView?.uiDelegate = nil
        navigation = nil
    }

    private func fail(_ view: WKWebView) {
        guard isCurrent(view) else { return }
        ready = false; started = false
        phase = .failed
        detachWebView()
    }

    func retry() {
        guard !closed, phase == .failed else { return }
        detachWebView()
        attempt = UUID(); ready = false; started = false
        // Do not reset the native event budget: retry must not increase its rate limit.
        webView = nil
        phase = .loading
        _ = makeWebView()
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
        guard navigation === self.navigation else { return }
        fail(webView)
    }
    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        guard navigation === self.navigation else { return }
        fail(webView)
    }
    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) { fail(webView) }

    static func document(_ html: String) -> String {
        let csp = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; font-src 'none'; connect-src 'none'; media-src 'none'; frame-src 'none'; worker-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'"
        let bootstrap = """
        <script>
        (() => {
          // WebRTC does not use fetch and is not reliably covered by CSP connect-src.
          for (const key of ['RTCPeerConnection','webkitRTCPeerConnection','RTCDataChannel','WebTransport']) {
            Object.defineProperty(window, key, {value: undefined, writable: false, configurable: false});
          }
          let state = {};
          Object.defineProperty(window, 'softmax', {value: Object.freeze({
            get state() { return state; },
            emit(event, payload = {}) { parent.postMessage({event, payload}, '*'); }
          })});
          addEventListener('message', e => {
            if (e.source !== parent || e.data?.method !== 'display.update') return;
            state = e.data.state;
            dispatchEvent(new CustomEvent('softmax:state', {detail: state}));
          });
          parent.postMessage({ready: true}, '*');
        })();
        </script>
        """
        // Keep scrollIntoView targets off the exact viewport edge: fractional
        // pageZoom can round that edge outward and clip an otherwise reachable control.
        let inner = "<!doctype html><meta charset='utf-8'><meta http-equiv='Content-Security-Policy' content=\"\(csp)\"><style>:root{color-scheme:light dark;--softmax-text-size:13px;--softmax-background:Canvas;--softmax-foreground:CanvasText;scroll-padding:1px}body{margin:16px;font:var(--softmax-text-size) system-ui;background:var(--softmax-background);color:var(--softmax-foreground);overflow-wrap:anywhere}*{box-sizing:border-box}img,svg,canvas{max-width:100%}</style>" + bootstrap + html
        let encoded = inner.replacingOccurrences(of: "&", with: "&amp;").replacingOccurrences(of: "\"", with: "&quot;")
            .replacingOccurrences(of: "<", with: "&lt;").replacingOccurrences(of: ">", with: "&gt;")
        return """
        <!doctype html><meta charset='utf-8'>
        <meta http-equiv='Content-Security-Policy' content="default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; frame-src about:; connect-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'">
        <style>html,body{margin:0;width:100%;height:100%;overflow:hidden}iframe{border:0;width:100%;height:100%;display:block}</style>
        <iframe title="Interactive UI" sandbox="allow-scripts" srcdoc="\(encoded)"></iframe>
        """
    }
    // Runs at document start in the trusted main frame only; DOM messages cross
    // worlds, but the handler and relay globals never enter caller's page world.
    static let relayScript = """
        window.sendState = state => document.querySelector('iframe')?.contentWindow.postMessage({method:'display.update',state}, '*');
        (() => {
          let readyForwarded = false, tokens = 20, tokenTime = performance.now();
          const encoder = new TextEncoder();
          // Bound traversal before JSON.stringify: even rejected objects must not
          // allocate an unbounded serialization in this trusted realm.
          const boundedPayload = payload => {
            let nodes = 512, characters = 0;
            const visit = (value, depth) => {
              if (--nodes < 0 || depth > 32) throw 0;
              if (value === null || typeof value === 'boolean') return;
              if (typeof value === 'number' && Number.isFinite(value)) return;
              if (typeof value === 'string') {
                characters += value.length;
                if (characters > 4096) throw 0;
                return;
              }
              if (!value || typeof value !== 'object') throw 0;
              if (Array.isArray(value)) {
                if (value.length > nodes) throw 0;
                for (const item of value) visit(item, depth + 1);
              } else {
                const proto = Object.getPrototypeOf(value);
                if (proto !== Object.prototype && proto !== null) throw 0;
                for (const key in value) {
                  if (!Object.hasOwn(value, key)) continue;
                  characters += key.length;
                  if (characters > 4096) throw 0;
                  visit(value[key], depth + 1);
                }
              }
            };
            visit(payload, 0);
            const json = JSON.stringify(payload);
            if (encoder.encode(json).byteLength > 4096) throw 0;
            return JSON.parse(json);
          };
          addEventListener('message', e => {
            const box = document.querySelector('iframe');
            if (!box || e.source !== box.contentWindow) return;
            const value = e.data;
            if (!value || typeof value !== 'object' || Array.isArray(value)) return;
            if (value.ready === true) {
              if (readyForwarded) return;
              let count = 0;
              for (const key in value) { if (Object.hasOwn(value, key) && ++count > 1) return; }
              readyForwarded = true;
              window.webkit.messageHandlers.liveUI.postMessage({ready:true});
              return;
            }
            // Charge attempts before shape/size validation, not just accepted events.
            const now = performance.now();
            if (now - tokenTime >= 1000) { tokens = 20; tokenTime = now; }
            if (tokens <= 0) return;
            tokens--;
            let count = 0;
            for (const key in value) {
              if (!Object.hasOwn(value, key)) continue;
              if (++count > 2 || (key !== 'event' && key !== 'payload')) return;
            }
            if (count !== 2 || typeof value.event !== 'string' ||
                !/^[A-Za-z0-9_-]{1,64}$/.test(value.event) ||
                !value.payload || typeof value.payload !== 'object' || Array.isArray(value.payload)) return;
            try {
              const payload = boundedPayload(value.payload);
              window.webkit.messageHandlers.liveUI.postMessage({event:value.event, payload});
            } catch { /* Invalid, deep, cyclic or oversized observations are dropped. */ }
          });
        })();
        """
    func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage) {
        guard let source = message.webView, isCurrent(source), started,
              userContentController === source.configuration.userContentController else { return }
        receivedMessageCount += 1
        guard message.frameInfo.isMainFrame, let value = message.body as? [String: Any] else { return }
        if value.count == 1, value["ready"] as? Bool == true {
            // Defense in depth: readiness cannot schedule another state transfer,
            // even if a duplicate reaches native code outside the parent relay.
            guard !ready else { return }
            ready = true; readinessTimeout?.cancel(); phase = .ready; sendState(); return
        }
        let now = ProcessInfo.processInfo.systemUptime
        if now - tokenTime >= 1 { tokens = 20; tokenTime = now }
        guard tokens > 0 else { return }
        tokens -= 1
        guard Set(value.keys) == ["event", "payload"], let name = value["event"] as? String,
              let object = value["payload"] as? [String: Any],
              let payload = try? DisplayUIState(object), let event = try? DisplayUIEvent(name: name, payload: payload) else { return }
        handler?(event)
    }
    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
                 decisionHandler: @escaping @MainActor @Sendable (WKNavigationActionPolicy) -> Void) {
        // Only the initial local parent and srcdoc frame. No links, downloads, redirects or external schemes.
        let initial = started && action.navigationType == .other &&
            ["about:blank", "about:srcdoc"].contains(action.request.url?.absoluteString ?? "")
        decisionHandler(isCurrent(webView) && initial ? .allow : .cancel)
    }
    func webView(_ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration,
                 for navigationAction: WKNavigationAction, windowFeatures: WKWindowFeatures) -> WKWebView? { nil }
    func webView(_ webView: WKWebView, runOpenPanelWith parameters: WKOpenPanelParameters,
                 initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping @MainActor @Sendable ([URL]?) -> Void) {
        completionHandler(nil) // HTML file inputs may not import host files.
    }
    func webView(_ webView: WKWebView, requestMediaCapturePermissionFor origin: WKSecurityOrigin,
                 initiatedByFrame frame: WKFrameInfo, type: WKMediaCaptureType,
                 decisionHandler: @escaping @MainActor @Sendable (WKPermissionDecision) -> Void) { decisionHandler(.deny) }
    func release() {
        guard !closed else { return }
        closed = true; handler = nil; ready = false; started = false
        attempt = UUID(); phase = .closed
        detachWebView()
        webView = nil
    }
}

struct LiveUISurfaceView: View {
    @ObservedObject var session: LiveUISession
    var body: some View {
        ZStack {
            LiveUIContent(session: session)
                .opacity(session.phase == .ready ? 1 : 0)
                .accessibilityHidden(session.phase != .ready)
                .allowsHitTesting(session.phase == .ready)
            if session.phase == .failed {
                SurfaceFailureView(source: "live-ui", message: "Unable to load Interactive UI") { session.retry() }
            } else if session.phase == .loading {
                ProgressView("Loading Interactive UI…")
                    .accessibilityIdentifier("live-ui.loading")
            }
        }
    }
}

private struct LiveUIContent: NSViewRepresentable {
    let session: LiveUISession
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.softmaxTextScale) private var textScale
    func makeNSView(context: Context) -> NSView { NSView() }
    func updateNSView(_ container: NSView, context: Context) {
        guard session.phase != .closed else {
            container.subviews.forEach { $0.removeFromSuperview() }; return
        }
        let view = session.makeWebView()
        if view.superview !== container {
            container.subviews.forEach { $0.removeFromSuperview() }
            view.frame = container.bounds
            view.autoresizingMask = [.width, .height]
            container.addSubview(view)
        }
        view.appearance = NSAppearance(named: colorScheme == .dark ? .darkAqua : .aqua)
        // Settings updates zoom the current document without discarding edits or state.
        if view.pageZoom != textScale { view.pageZoom = textScale }
    }
}

import AppKit
import SwiftUI
import WebKit
import SoftmaxCore

/// Each instance has a private ephemeral store and an opaque-origin, script-only sandbox frame.
/// No caller HTML is inserted into the privileged parent document.
@MainActor final class LiveUISession: NSObject, WKScriptMessageHandler, WKNavigationDelegate, WKUIDelegate {
    private(set) var webView: WKWebView?
    private var state: DisplayUIState
    private var handler: (@MainActor (DisplayUIEvent) -> Void)?
    private var ready = false
    private var closed = false
    private var started = false
    private var tokens = 20
    private var tokenTime = ProcessInfo.processInfo.systemUptime
    private let ui: DisplayLiveUI
    init(ui: DisplayLiveUI) { self.ui = ui; state = ui.state; super.init() }

    func configure(_ handler: @escaping @MainActor (DisplayUIEvent) -> Void) { self.handler = handler }
    func update(_ state: DisplayUIState) -> Bool {
        guard !closed else { return false }
        self.state = state
        sendState()
        return true
    }
    private func sendState() {
        guard ready, !closed else { return }
        webView?.callAsyncJavaScript("window.sendState(JSON.parse(value))", arguments: ["value": state.json],
                                    in: nil, in: .page, completionHandler: nil)
    }
    func makeWebView() -> WKWebView {
        if let webView { return webView }
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        // WebKit disables PeerConnection at the page/process boundary in Lockdown Mode,
        // including initial about:blank realms created synchronously by caller script.
        // Global constructor overrides and document CSP cannot enforce this denial.
        config.defaultWebpagePreferences.isLockdownModeEnabled = true
        config.preferences.javaScriptCanOpenWindowsAutomatically = false
        config.mediaTypesRequiringUserActionForPlayback = .all
        config.userContentController.add(self, name: "liveUI")
        let view = WKWebView(frame: .zero, configuration: config)
        view.navigationDelegate = self; view.uiDelegate = self
        view.setAccessibilityLabel("Interactive UI — offline sandbox")
        webView = view
        // Install before loading; on failure show nothing, never fall back to an unfiltered page.
        WKContentRuleListStore.default().compileContentRuleList(forIdentifier: "softmax-live-ui-deny-network",
            encodedContentRuleList: #"[{"trigger":{"url-filter":".*"},"action":{"type":"block"}},{"trigger":{"url-filter":"^data:image/","resource-type":["image"]},"action":{"type":"ignore-previous-rules"}}]"#) { [weak self, weak view] rules, _ in
            Task { @MainActor in
                guard let self, let view, let rules, !self.closed else { return }
                view.configuration.userContentController.add(rules)
                self.started = true
                view.loadHTMLString(Self.document(self.ui.html), baseURL: nil)
            }
        }
        return view
    }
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
        let inner = "<!doctype html><meta charset='utf-8'><meta http-equiv='Content-Security-Policy' content=\"\(csp)\"><style>:root{color-scheme:light dark;--softmax-text-size:13px;--softmax-background:Canvas;--softmax-foreground:CanvasText}body{margin:16px;font:var(--softmax-text-size) system-ui;background:var(--softmax-background);color:var(--softmax-foreground);overflow-wrap:anywhere}*{box-sizing:border-box}img,svg,canvas{max-width:100%}</style>" + bootstrap + html
        let encoded = inner.replacingOccurrences(of: "&", with: "&amp;").replacingOccurrences(of: "\"", with: "&quot;")
            .replacingOccurrences(of: "<", with: "&lt;").replacingOccurrences(of: ">", with: "&gt;")
        return """
        <!doctype html><meta charset='utf-8'>
        <meta http-equiv='Content-Security-Policy' content="default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; frame-src about:; connect-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'">
        <style>html,body{margin:0;width:100%;height:100%;overflow:hidden}iframe{border:0;width:100%;height:100%;display:block}</style>
        <iframe title="Interactive UI" sandbox="allow-scripts" srcdoc="\(encoded)"></iframe>
        <script>
        const box = document.querySelector('iframe');
        window.sendState = state => box.contentWindow.postMessage({method:'display.update',state}, '*');
        (() => {
          let readyForwarded = false;
          addEventListener('message', e => {
            if (e.source !== box.contentWindow) return;
            if (e.data?.ready === true) {
              if (readyForwarded || Object.keys(e.data).length !== 1) return;
              readyForwarded = true;
            }
            window.webkit.messageHandlers.liveUI.postMessage(e.data);
          });
        })();
        </script>
        """
    }
    func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage) {
        guard !closed, message.frameInfo.isMainFrame, let value = message.body as? [String: Any] else { return }
        if value.count == 1, value["ready"] as? Bool == true {
            // Defense in depth: readiness cannot schedule another state transfer,
            // even if a duplicate reaches native code outside the parent relay.
            guard !ready else { return }
            ready = true; sendState(); return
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
        decisionHandler(!closed && initial ? .allow : .cancel)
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
        closed = true; handler = nil; ready = false
        webView?.stopLoading()
        webView?.configuration.userContentController.removeScriptMessageHandler(forName: "liveUI")
        webView?.navigationDelegate = nil; webView?.uiDelegate = nil
        webView = nil
    }
}

struct LiveUISurfaceView: NSViewRepresentable {
    let session: LiveUISession
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.sizeCategory) private var sizeCategory
    func makeNSView(context: Context) -> WKWebView { session.makeWebView() }
    func updateNSView(_ view: WKWebView, context: Context) {
        view.appearance = NSAppearance(named: colorScheme == .dark ? .darkAqua : .aqua)
        view.pageZoom = sizeCategory.isAccessibilityCategory ? 1.5 : (sizeCategory > .large ? 1.2 : 1)
    }
}

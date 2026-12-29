import SoftmaxCore
import SwiftUI
import WebKit

/// Navigation/popup/download policy for a web surface. Mirrors the Console's strict approach
/// (`ConsoleWindowController.navigationPolicy`) but admits user-visible https/loopback/file URLs
/// through `DisplayURLPolicy`. `javascript:`, `data:`, `blob:` and custom schemes are cancelled.
@MainActor final class WebSurfaceCoordinator: NSObject, ObservableObject, WKNavigationDelegate, WKUIDelegate, WKDownloadDelegate {
    @Published private(set) var failure: String?
    private var requestedURL: URL?
    private var activeNavigation: WKNavigation?
    private var rejectedHTTPResponse = false
    private let retiredNavigations = NSHashTable<WKNavigation>.weakObjects()
    let policy: DisplayURLPolicy
    weak var webView: WKWebView?

    init(policy: DisplayURLPolicy) { self.policy = policy }

    func load(_ url: URL) {
        requestedURL = url
        failure = nil
        rejectedHTTPResponse = false
        if let activeNavigation { retiredNavigations.add(activeNavigation) }
        activeNavigation = nil
        guard let webView else { return }
        if url.isFileURL {
            activeNavigation = webView.loadFileURL(url, allowingReadAccessTo: WebSurfaceView.readAccessScope(for: url))
        } else {
            activeNavigation = webView.load(URLRequest(url: url))
        }
    }

    func retry() {
        if let requestedURL { load(requestedURL) }
    }

    private func navigationFailed(_ error: Error) {
        let error = error as NSError
        // WebKit reports policy refusals (including downloads) as interrupted frame loads.
        guard !(error.domain == NSURLErrorDomain && error.code == NSURLErrorCancelled),
              !(error.domain == "WebKitErrorDomain" && error.code == 102) else { return }
        failure = "Unable to load page from \(displaySourceName(requestedURL))"
    }

    func webView(_ webView: WKWebView, didStartProvisionalNavigation navigation: WKNavigation!) {
        if let navigation, retiredNavigations.contains(navigation) { return }
        if let activeNavigation, activeNavigation !== navigation { retiredNavigations.add(activeNavigation) }
        activeNavigation = navigation
        rejectedHTTPResponse = false
        failure = nil
    }

    func webView(_ webView: WKWebView, didReceiveServerRedirectForProvisionalNavigation navigation: WKNavigation!) {
        guard navigation === activeNavigation else { return }
        requestedURL = webView.url ?? requestedURL
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        guard navigation === activeNavigation, !rejectedHTTPResponse else { return }
        requestedURL = webView.url ?? requestedURL
        failure = nil
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
        guard navigation === activeNavigation else { return }
        navigationFailed(error)
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        guard navigation === activeNavigation else { return }
        navigationFailed(error)
    }

    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        failure = "Unable to load page from \(displaySourceName(requestedURL))"
    }

    /// `current` is the page the navigation starts from: remote (non-file) content may never pivot to
    /// a local `file://` URL, even one under an allowed folder.
    static func navigationPolicy(for url: URL?, policy: DisplayURLPolicy, from current: URL? = nil) -> WKNavigationActionPolicy {
        if url?.isFileURL == true, let current, !current.isFileURL, current.scheme != nil, current.absoluteString != "about:blank" {
            return .cancel
        }
        return policy.allowsNavigation(to: url) ? .allow : .cancel
    }

    /// Popup decision: the URL to load inside the same surface, or nil when the popup is refused.
    static func popupTarget(for url: URL?, policy: DisplayURLPolicy, from current: URL?) -> URL? {
        navigationPolicy(for: url, policy: policy, from: current) == .allow ? url : nil
    }

    static func makeConfiguration() -> WKWebViewConfiguration {
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.preferences.javaScriptCanOpenWindowsAutomatically = false
        return config
    }

    func webView(_ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction,
                 decisionHandler: @escaping @MainActor @Sendable (WKNavigationActionPolicy) -> Void) {
        // Downloads are refused: a navigation that would become one is cancelled below.
        if navigationAction.shouldPerformDownload { decisionHandler(.cancel); return }
        let decision = Self.navigationPolicy(for: navigationAction.request.url, policy: policy, from: webView.url)
        if decision == .allow, navigationAction.targetFrame?.isMainFrame == true {
            requestedURL = navigationAction.request.url
        }
        decisionHandler(decision)
    }

    func webView(_ webView: WKWebView, decidePolicyFor navigationResponse: WKNavigationResponse,
                 decisionHandler: @escaping @MainActor @Sendable (WKNavigationResponsePolicy) -> Void) {
        // MIME/download refusals remain refusals, not recoverable page errors.
        guard navigationResponse.canShowMIMEType else { decisionHandler(.cancel); return }
        if navigationResponse.isForMainFrame,
           let response = navigationResponse.response as? HTTPURLResponse,
           response.statusCode >= 400 {
            // Response callbacks have no WKNavigation identity. Ignore a response belonging to
            // a replaced request; terminal callbacks below are fenced by navigation identity.
            // Fragments identify document locations, not HTTP resources. Keep the original
            // requested URL for retry, but compare the URLs actually sent to the server.
            var responseResource = response.url.flatMap { URLComponents(url: $0, resolvingAgainstBaseURL: true) }
            var requestedResource = requestedURL.flatMap { URLComponents(url: $0, resolvingAgainstBaseURL: true) }
            responseResource?.fragment = nil
            requestedResource?.fragment = nil
            if let responseResource, responseResource == requestedResource {
                rejectedHTTPResponse = true
                failure = "Unable to load page from \(displaySourceName(requestedURL)) (HTTP \(response.statusCode))"
            }
            decisionHandler(.cancel)
            return
        }
        decisionHandler(.allow)
    }

    /// Popups load in the same surface when allowed; they never open a second window.
    func webView(_ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration,
                 for navigationAction: WKNavigationAction, windowFeatures: WKWindowFeatures) -> WKWebView? {
        if let url = Self.popupTarget(for: navigationAction.request.url, policy: policy, from: webView.url) {
            webView.load(URLRequest(url: url))
        }
        return nil
    }

    func webView(_ webView: WKWebView, navigationAction: WKNavigationAction, didBecome download: WKDownload) {
        download.cancel(nil)
    }

    func webView(_ webView: WKWebView, navigationResponse: WKNavigationResponse, didBecome download: WKDownload) {
        download.cancel(nil)
    }

    func download(_ download: WKDownload, decideDestinationUsing response: URLResponse, suggestedFilename: String,
                  completionHandler: @escaping @MainActor @Sendable (URL?) -> Void) {
        completionHandler(nil)
    }

    // Dialogs and file pickers from page content are refused outright.
    func webView(_ webView: WKWebView, runOpenPanelWith parameters: WKOpenPanelParameters,
                 initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping @MainActor @Sendable ([URL]?) -> Void) {
        completionHandler(nil)
    }
}

/// Only a host or file name belongs in load errors, never credentials, a path or a query.
func displaySourceName(_ url: URL?) -> String {
    guard let url else { return "this source" }
    return url.isFileURL ? url.lastPathComponent : (url.host ?? "this source")
}

struct WebSurfaceView: View {
    let url: URL
    @StateObject private var coordinator: WebSurfaceCoordinator

    init(url: URL, policy: DisplayURLPolicy) {
        self.url = url
        _coordinator = StateObject(wrappedValue: WebSurfaceCoordinator(policy: policy))
    }

    var body: some View {
        ZStack {
            WebSurfaceContent(url: url, coordinator: coordinator)
            if let failure = coordinator.failure {
<<<<<<< 1949ae507459dca1968bb800e279ffe20ed3e51e
                SurfaceFailureView(source: "web", message: failure) { coordinator.retry() }
=======
                WebSurfaceFailureNotice(message: failure, retry: coordinator.retry)
>>>>>>> 7a70821915b2bbf388255a050a37e2d2f9cd44ff
            }
        }
    }

    static func readAccessScope(for url: URL, surfacesFolder: URL = DisplayURLPolicy.defaultSurfacesFolder()) -> URL {
        WebSurfaceContent.readAccessScope(for: url, surfacesFolder: surfacesFolder)
    }
}

/// AppKit controls, so tests can measure their geometry and contrast at the minimum window size.
/// Semantic native colors retain contrast in both appearances; long host names wrap.
struct WebSurfaceFailureNotice: NSViewRepresentable {
    let message: String
    let retry: () -> Void

    final class Controls: NSView {
        let message = NSTextField(wrappingLabelWithString: "")
        let button = NSButton(title: "Try again", target: nil, action: nil)
        var retry: () -> Void = {}

        override init(frame: NSRect) {
            super.init(frame: frame)
            message.isSelectable = false
            message.textColor = .labelColor
            message.font = .systemFont(ofSize: 13)
            message.alignment = .center
            message.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            button.bezelStyle = .rounded
            button.target = self
            button.action = #selector(tryAgain)
            message.setAccessibilityIdentifier("webFailureMessage")
            button.setAccessibilityIdentifier("webFailureRetry")
            let stack = NSStackView(views: [message, button])
            stack.orientation = .vertical
            stack.alignment = .centerX
            stack.spacing = 12
            stack.translatesAutoresizingMaskIntoConstraints = false
            addSubview(stack)
            // Below required: SwiftUI may probe an empty frame, where the margins cannot hold.
            let width = message.widthAnchor.constraint(equalTo: widthAnchor, constant: -40)
            width.priority = .defaultHigh
            NSLayoutConstraint.activate([
                stack.centerXAnchor.constraint(equalTo: centerXAnchor),
                stack.centerYAnchor.constraint(equalTo: centerYAnchor),
                width
            ])
        }
        required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
        override func draw(_ dirtyRect: NSRect) {
            NSColor.windowBackgroundColor.setFill()
            bounds.fill()
        }
        @objc private func tryAgain() { retry() }
    }

    // Not `.zero`: the message needs a width for its first layout.
    func makeNSView(context: Context) -> Controls { Controls(frame: NSRect(x: 0, y: 0, width: 320, height: 240)) }
    func updateNSView(_ view: Controls, context: Context) {
        view.message.stringValue = message
        view.retry = retry
    }
    func sizeThatFits(_ proposal: ProposedViewSize, nsView: Controls, context: Context) -> CGSize? {
        proposal.replacingUnspecifiedDimensions(by: CGSize(width: 320, height: 240))
    }
}

private struct WebSurfaceContent: NSViewRepresentable {
    let url: URL
    let coordinator: WebSurfaceCoordinator

    func makeCoordinator() -> WebSurfaceCoordinator { coordinator }

    func makeNSView(context: Context) -> WKWebView {
        let view = WKWebView(frame: .zero, configuration: WebSurfaceCoordinator.makeConfiguration())
        view.navigationDelegate = context.coordinator
        view.uiDelegate = context.coordinator
        context.coordinator.webView = view
        context.coordinator.load(url)
        return view
    }

    func updateNSView(_ view: WKWebView, context: Context) {}

    /// Narrowest grant: the file itself when it lies outside the Softmax surfaces folder (user-picked
    /// files); inside the surfaces folder the page's own directory, so bundled assets keep working.
    static func readAccessScope(for url: URL, surfacesFolder: URL = DisplayURLPolicy.defaultSurfacesFolder()) -> URL {
        let parent = url.deletingLastPathComponent()
        let resolved = url.standardizedFileURL.resolvingSymlinksInPath().pathComponents
        let root = surfacesFolder.standardizedFileURL.resolvingSymlinksInPath().pathComponents
        return resolved.count > root.count && Array(resolved.prefix(root.count)) == root ? parent : url
    }

    static func dismantleNSView(_ view: WKWebView, coordinator: WebSurfaceCoordinator) {
        view.stopLoading()
        view.navigationDelegate = nil
        view.uiDelegate = nil
    }
}

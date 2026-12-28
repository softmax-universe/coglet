import SoftmaxCore
import SwiftUI
import WebKit

/// Navigation/popup/download policy for a web surface. Mirrors the Console's strict approach
/// (`ConsoleWindowController.navigationPolicy`) but admits user-visible https/loopback/file URLs
/// through `DisplayURLPolicy`. `javascript:`, `data:`, `blob:` and custom schemes are cancelled.
@MainActor final class WebSurfaceCoordinator: NSObject, ObservableObject, WKNavigationDelegate, WKUIDelegate, WKDownloadDelegate {
    @Published private(set) var failure: String?
    private var requestedURL: URL?
    let policy: DisplayURLPolicy
    weak var webView: WKWebView?

    init(policy: DisplayURLPolicy) { self.policy = policy }

    func load(_ url: URL) {
        requestedURL = url
        failure = nil
        guard let webView else { return }
        if url.isFileURL {
            webView.loadFileURL(url, allowingReadAccessTo: WebSurfaceView.readAccessScope(for: url))
        } else {
            webView.load(URLRequest(url: url))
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
        failure = nil
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        requestedURL = webView.url ?? requestedURL
        failure = nil
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
        navigationFailed(error)
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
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
        decisionHandler(Self.navigationPolicy(for: navigationAction.request.url, policy: policy, from: webView.url))
    }

    func webView(_ webView: WKWebView, decidePolicyFor navigationResponse: WKNavigationResponse,
                 decisionHandler: @escaping @MainActor @Sendable (WKNavigationResponsePolicy) -> Void) {
        decisionHandler(navigationResponse.canShowMIMEType ? .allow : .cancel)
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
                VStack(spacing: 12) {
                    Text(verbatim: failure)
                    Button("Try again") { coordinator.retry() }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(.background)
            }
        }
    }

    static func readAccessScope(for url: URL, surfacesFolder: URL = DisplayURLPolicy.defaultSurfacesFolder()) -> URL {
        WebSurfaceContent.readAccessScope(for: url, surfacesFolder: surfacesFolder)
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
        if url.isFileURL {
            // WebKit can only grant read access to a file or folder. A single HTML file gets just itself
            // (so it cannot read siblings such as ~/Downloads); a directory the user picked, or an
            // `index.html`-style page that needs its own assets, gets exactly that directory.
            view.loadFileURL(url, allowingReadAccessTo: Self.readAccessScope(for: url))
        } else {
            view.load(URLRequest(url: url))
        }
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

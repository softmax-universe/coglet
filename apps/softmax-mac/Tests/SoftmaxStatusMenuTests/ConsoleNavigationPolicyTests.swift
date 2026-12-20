import WebKit
import XCTest
@testable import Softmax

/// Pins the Console WebView's navigation policy and the `softmax-console://` scheme handler:
/// only `softmax-console://app` may load, popups are refused, and the handler serves only
/// index/host/allowlisted names with the CSP + no-store headers.
@MainActor
final class ConsoleNavigationPolicyTests: XCTestCase {
    // MARK: Navigation policy

    func testOnlyConsoleSchemeAndHostIsAllowed() {
        XCTAssertEqual(ConsoleWindowController.navigationPolicy(for: URL(string: "softmax-console://app/index.html")), .allow)
        XCTAssertEqual(ConsoleWindowController.navigationPolicy(for: URL(string: "softmax-console://app/")), .allow)
    }

    func testEverythingElseIsCancelled() {
        XCTAssertEqual(ConsoleWindowController.navigationPolicy(for: nil), .cancel)
        let refused = [
            "https://app/", "http://app/", "file:///etc/passwd", "about:blank",
            "javascript:alert(1)", "data:text/html,x",
            "softmax-console://evil/", "softmax-console://app.evil/", "softmax-console:///index.html",
        ]
        for raw in refused {
            XCTAssertEqual(ConsoleWindowController.navigationPolicy(for: URL(string: raw)), .cancel, raw)
        }
    }

    func testPopupWindowsAreRefused() {
        let controller = ConsoleWindowController(model: ShellModel(), onVisibilityChanged: {})
        let popup = controller.webView(WKWebView(), createWebViewWith: WKWebViewConfiguration(),
                                       for: WKNavigationAction(), windowFeatures: WKWindowFeatures())
        XCTAssertNil(popup)
    }

    // MARK: Scheme handler

    private final class TaskDouble: NSObject, WKURLSchemeTask {
        let request: URLRequest
        var responses: [URLResponse] = []
        var bodies: [Data] = []
        var finished = 0
        init(_ raw: String) {
            // URL(string:) keeps `..`, `//` and `%2e%2e` verbatim, which is what we want to probe.
            request = URLRequest(url: URL(string: raw)!)
        }
        func didReceive(_ response: URLResponse) { responses.append(response) }
        func didReceive(_ data: Data) { bodies.append(data) }
        func didFinish() { finished += 1 }
        func didFailWithError(_ error: any Error) {}
        func didPerformRedirection(_ response: HTTPURLResponse, newRequest request: URLRequest) {}
    }

    private func serve(_ raw: String) -> (task: TaskDouble, http: HTTPURLResponse?) {
        let task = TaskDouble(raw)
        ConsoleSchemeHandler().webView(WKWebView(), start: task)
        return (task, task.responses.first as? HTTPURLResponse)
    }

    private func assertServed(_ raw: String, mime: String, file: StaticString = #filePath, line: UInt = #line) -> String {
        let (task, http) = serve(raw)
        XCTAssertEqual(http?.statusCode, 200, raw, file: file, line: line)
        XCTAssertEqual(http?.value(forHTTPHeaderField: "Content-Type"), mime, raw, file: file, line: line)
        XCTAssertEqual(http?.value(forHTTPHeaderField: "Content-Security-Policy"), ConsoleSchemeHandler.csp,
                       raw, file: file, line: line)
        XCTAssertEqual(http?.value(forHTTPHeaderField: "Cache-Control"), "no-store", raw, file: file, line: line)
        XCTAssertEqual(task.finished, 1, raw, file: file, line: line)
        return String(decoding: task.bodies.reduce(Data(), +), as: UTF8.self)
    }

    private func assertRefused(_ raw: String, status: Int, file: StaticString = #filePath, line: UInt = #line) {
        let (task, http) = serve(raw)
        XCTAssertEqual(http?.statusCode, status, raw, file: file, line: line)
        XCTAssertTrue(task.bodies.isEmpty, "no body for \(raw)", file: file, line: line)
        XCTAssertNil(http?.value(forHTTPHeaderField: "Content-Security-Policy"), raw, file: file, line: line)
        XCTAssertEqual(task.finished, 1, raw, file: file, line: line)
    }

    func testForeignSchemeOrHostIs403WithNoBody() {
        for raw in ["https://app/index.html", "softmax-console://evil/index.html",
                    "softmax-console://app.evil/index.html", "softmax-console:///index.html"] {
            assertRefused(raw, status: 403)
        }
    }

    func testIndexServesHTMLWithMetaCSP() {
        for raw in ["softmax-console://app/index.html", "softmax-console://app/"] {
            let body = assertServed(raw, mime: "text/html; charset=utf-8")
            XCTAssertTrue(body.contains("http-equiv=\"Content-Security-Policy\" content=\"\(ConsoleSchemeHandler.csp)\""), raw)
        }
    }

    func testHostModuleServesJavaScript() {
        let body = assertServed("softmax-console://app/host.mjs", mime: "text/javascript; charset=utf-8")
        XCTAssertTrue(body.contains("createObservabilityUI"))
    }

    func testTraversalAndUnknownNamesAre404() {
        // Allowlisted names (index.mjs, styles.css, ...) are deliberately not probed here: the test
        // host is Softmax.app, which bundles observability-ui, so they legitimately resolve.
        for raw in ["softmax-console://app/../host.mjs", "softmax-console://app//x",
                    "softmax-console://app/%2e%2e/x", "softmax-console://app/unknown.js",
                    "softmax-console://app/sub/index.mjs", "softmax-console://app/Info.plist"] {
            let (task, http) = serve(raw)
            XCTAssertEqual(http?.statusCode, 404, raw)
            XCTAssertTrue(task.bodies.isEmpty, raw)
        }
    }
}

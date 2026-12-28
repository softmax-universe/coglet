import AppKit
import Network
import SoftmaxCore
import SwiftUI
import WebKit
import XCTest
@testable import Softmax

@MainActor
final class WebSurfaceHTTPFailureTests: XCTestCase {
    private func waitUntil(_ condition: () -> Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
        let deadline = Date().addingTimeInterval(8)
        while !condition(), Date() < deadline { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertTrue(condition(), file: file, line: line)
    }

    private func makeWeb() -> (WebSurfaceCoordinator, WKWebView) {
        let owner = WebSurfaceCoordinator(policy: DisplayURLPolicy(allowedFolders: []))
        let web = WKWebView(frame: NSRect(x: 0, y: 0, width: 320, height: 240),
                            configuration: WebSurfaceCoordinator.makeConfiguration())
        owner.webView = web
        web.navigationDelegate = owner
        return (owner, web)
    }

    func testHTML404And503RetryTheRequestedURLAndRecoverTo200() async throws {
        for (status, fragment) in [(404, ""), (503, ""), (404, "#section"), (503, "#section")] {
            let server = try await HTTPFixture()
            defer { server.stop() }
            server.status = status
            let (owner, web) = makeWeb()
            defer { web.stopLoading(); web.navigationDelegate = nil }
            let url = server.url("/private-path?token=not-for-the-notice\(fragment)")
            owner.load(url)
            try await waitUntil { owner.failure != nil }
            XCTAssertEqual(owner.failure, "Unable to load page from 127.0.0.1 (HTTP \(status))")
            XCTAssertFalse(web.configuration.websiteDataStore.isPersistent)
            // A policy-interruption callback must neither remove nor replace the HTTP notice.
            let notice = owner.failure
            owner.webView(web, didFail: nil, withError: NSError(domain: "WebKitErrorDomain", code: 102))
            XCTAssertEqual(owner.failure, notice)
            server.status = 200
            owner.retry()
            try await waitUntil { web.title == "fixture-ok" && !web.isLoading }
            XCTAssertNil(owner.failure)
            XCTAssertEqual(web.url, url) // Retry preserves the requested document fragment.
            XCTAssertEqual(server.paths.filter { $0 == "/private-path?token=not-for-the-notice" }.count, 2)
        }
    }

    func testNormalPageAndFailedSubresourcesAreNotWholePageFailures() async throws {
        let server = try await HTTPFixture()
        defer { server.stop() }
        let (owner, web) = makeWeb()
        defer { web.stopLoading(); web.navigationDelegate = nil }
        owner.load(server.url("/normal"))
        try await waitUntil { web.title == "fixture-ok" && !web.isLoading }
        XCTAssertNil(owner.failure)
        owner.load(server.url("/resources"))
        try await waitUntil { server.paths.contains("/missing-image") && web.title == "resources-ok" && !web.isLoading }
        XCTAssertNil(owner.failure)
        // Iframe responses go through navigation-response policy but are not main-frame errors.
        XCTAssertTrue(server.paths.contains("/missing-frame"))
    }

    func testReplacementDoesNotLeaveAnObsoleteError() async throws {
        let server = try await HTTPFixture()
        defer { server.stop() }
        let (owner, web) = makeWeb()
        defer { web.stopLoading(); web.navigationDelegate = nil }
        owner.load(server.url("/held"))
        try await waitUntil { server.held != nil }
        owner.load(server.url("/normal"))
        try await waitUntil { web.title == "fixture-ok" && !web.isLoading }
        server.releaseHeld()
        try await Task.sleep(for: .milliseconds(150))
        XCTAssertNil(owner.failure)
        XCTAssertEqual(web.url, server.url("/normal"))
        server.status = 503
        owner.load(server.url("/failed"))
        try await waitUntil { owner.failure != nil }
        server.status = 200
        owner.load(server.url("/normal"))
        try await waitUntil { web.title == "fixture-ok" && !web.isLoading }
        XCTAssertNil(owner.failure)
    }

    func testStaleTerminalCallbacksCannotCoverASuccessfulReplacement() async throws {
        let server = try await HTTPFixture()
        defer { server.stop() }
        let (owner, web) = makeWeb()
        defer { web.stopLoading(); web.navigationDelegate = nil }
        let old = try XCTUnwrap(web.load(URLRequest(url: server.url("/held"))))
        try await waitUntil { server.held != nil }
        owner.load(server.url("/normal"))
        try await waitUntil { web.title == "fixture-ok" && !web.isLoading }
        owner.webView(web, didStartProvisionalNavigation: old)
        owner.webView(web, didFail: old, withError: NSError(domain: NSURLErrorDomain, code: NSURLErrorTimedOut))
        owner.webView(web, didFailProvisionalNavigation: old,
                      withError: NSError(domain: NSURLErrorDomain, code: NSURLErrorCannotFindHost))
        owner.webView(web, didFinish: old)
        XCTAssertNil(owner.failure)
    }

    func testFailureSourceRedactsCredentialsPathAndQuery() {
        let owner = WebSurfaceCoordinator(policy: DisplayURLPolicy(allowedFolders: []))
        owner.load(URL(string: "https://user:password@example.com/private?token=hidden")!)
        owner.webView(WKWebView(), didFailProvisionalNavigation: nil,
                      withError: NSError(domain: NSURLErrorDomain, code: NSURLErrorCannotFindHost))
        XCTAssertEqual(owner.failure, "Unable to load page from example.com")
    }

    func testNoticeMinimumGeometryAndOneXContrastInBothAppearances() throws {
        for dark in [false, true] {
            var retries = 0
            let message = "Unable to load page from a-long-but-valid-host.example (HTTP 503)"
            let host = NSHostingView(rootView: WebSurfaceFailureNotice(message: message, retry: { retries += 1 })
                .environment(\.colorScheme, dark ? .dark : .light))
            let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 320, height: 240),
                                  styleMask: [.borderless], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
            window.contentView = host
            defer { window.contentView = nil; window.close() }
            host.frame = NSRect(x: 0, y: 0, width: 320, height: 240)
            window.orderBack(nil)
            host.layoutSubtreeIfNeeded()
            RunLoop.main.run(until: Date().addingTimeInterval(0.2))
            window.display()
            let elements = accessibilityElements(host)
            let label = try XCTUnwrap(elements.first { $0.accessibilityIdentifier() == "webFailureMessage" })
            let button = try XCTUnwrap(elements.first { $0.accessibilityIdentifier() == "webFailureRetry" })
            let content = window.convertToScreen(host.convert(host.bounds, to: nil))
            for element in [label, button] {
                XCTAssertTrue(content.insetBy(dx: -1, dy: -1).contains(element.accessibilityFrame()))
                XCTAssertGreaterThan(element.accessibilityFrame().height, 10)
            }
            XCTAssertFalse(label.accessibilityFrame().intersects(button.accessibilityFrame()))
            XCTAssertTrue(button.accessibilityPerformPress())
            XCTAssertEqual(retries, 1)

            let bitmap = try XCTUnwrap(NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 320, pixelsHigh: 240,
                bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
            bitmap.size = host.bounds.size // Explicit 1x, even on a Retina runner.
            host.cacheDisplay(in: host.bounds, to: bitmap)
            for element in [label, button] {
                let screen = window.convertFromScreen(element.accessibilityFrame())
                var rect = host.convert(screen, from: nil)
                if element.accessibilityIdentifier() == "webFailureRetry" {
                    rect = rect.insetBy(dx: 10, dy: 5) // Text and fill, not the button border.
                }
                // NSHostingView is flipped; bitmap coordinates have the same top-left origin.
                let region = host.isFlipped ? rect : NSRect(x: rect.minX, y: 240 - rect.maxY,
                                                          width: rect.width, height: rect.height)
                var low = 1.0, high = 0.0
                for y in max(0, Int(region.minY))..<min(240, Int(region.maxY)) {
                    for x in max(0, Int(region.minX))..<min(320, Int(region.maxX)) {
                        let value = try luminance(bitmap, x: x, y: y)
                        low = min(low, value); high = max(high, value)
                    }
                }
                XCTAssertGreaterThanOrEqual((high + 0.05) / (low + 0.05), 4.5,
                                           "1x text contrast: \(dark), \(element.accessibilityIdentifier() ?? "")")
            }
        }
    }

    func testAccessibilityTraversalIncludesVirtualNodesWithoutProtocolConformance() throws {
        let leaf = VirtualAccessibilityNode(identifier: "webFailureMessage")
        let root = VirtualAccessibilityNode(identifier: "root")
        root.children = [leaf, root] // A repeated node must not recurse forever.
        defer { root.children = [] }
        XCTAssertFalse((leaf as AnyObject) is any NSAccessibilityProtocol)
        let elements = accessibilityElements(root)
        XCTAssertEqual(elements.count, 2)
        let label = try XCTUnwrap(elements.first { $0.accessibilityIdentifier() == "webFailureMessage" })
        XCTAssertEqual(label.accessibilityFrame(), NSRect(x: 10, y: 20, width: 100, height: 40))
    }

    private final class VirtualAccessibilityNode: NSObject {
        let identifier: String
        var children: [Any] = []
        init(identifier: String) { self.identifier = identifier }
        @objc func accessibilityIdentifier() -> String? { identifier }
        @objc func accessibilityChildren() -> [Any]? { children }
        @objc func accessibilityFrame() -> NSRect { NSRect(x: 10, y: 20, width: 100, height: 40) }
    }

    /// SwiftUI's virtual accessibility nodes implement the Objective-C accessibility selectors
    /// without necessarily declaring NSAccessibilityProtocol conformance. Do not prune those
    /// nodes (and all their descendants) with a protocol cast.
    private struct AccessibilityNode {
        let object: AnyObject

        func accessibilityIdentifier() -> String? { object.accessibilityIdentifier?() }
        func accessibilityFrame() -> NSRect { object.accessibilityFrame?() ?? .zero }
        func accessibilityPerformPress() -> Bool { object.accessibilityPerformPress?() ?? false }
    }

    private func accessibilityElements(_ object: Any) -> [AccessibilityNode] {
        var visited = Set<ObjectIdentifier>()
        func visit(_ object: AnyObject) -> [AccessibilityNode] {
            guard visited.insert(ObjectIdentifier(object)).inserted else { return [] }
            let children = object.accessibilityChildren?() ?? []
            // Native subviews can bridge to a separate SwiftUI virtual accessibility tree.
            let subviews = (object as? NSView)?.subviews ?? []
            return [AccessibilityNode(object: object)]
                + (children + subviews).flatMap { visit($0 as AnyObject) }
        }
        return visit(object as AnyObject)
    }

    private func luminance(_ bitmap: NSBitmapImageRep, x: Int, y: Int) throws -> Double {
        let color = try XCTUnwrap(bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB))
        func linear(_ v: CGFloat) -> Double {
            v <= 0.04045 ? Double(v) / 12.92 : pow((Double(v) + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * linear(color.redComponent) + 0.7152 * linear(color.greenComponent) + 0.0722 * linear(color.blueComponent)
    }
}

/// Real loopback HTTP, including HTML error bodies and a held response; no external service.
@MainActor
private final class HTTPFixture {
    private let listener: NWListener
    private var connections: [NWConnection] = []
    var status = 200
    private(set) var paths: [String] = []
    private(set) var held: NWConnection?

    init() async throws {
        let parameters = NWParameters.tcp
        parameters.requiredLocalEndpoint = .hostPort(host: "127.0.0.1", port: .any)
        listener = try NWListener(using: parameters)
        listener.newConnectionHandler = { [weak self] connection in
            Task { @MainActor in self?.accept(connection) }
        }
        listener.start(queue: .main)
        let deadline = Date().addingTimeInterval(3)
        while listener.port == nil, Date() < deadline { try await Task.sleep(for: .milliseconds(10)) }
        guard listener.port != nil else { throw NSError(domain: "HTTPFixture", code: 1) }
    }

    func url(_ path: String) -> URL { URL(string: "http://127.0.0.1:\(listener.port!.rawValue)\(path)")! }

    private func accept(_ connection: NWConnection) {
        connections.append(connection)
        connection.start(queue: .main)
        receive(connection, bytes: Data())
    }

    private func receive(_ connection: NWConnection, bytes: Data) {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 16384) { [weak self] data, _, done, error in
            Task { @MainActor in
                guard let self else { return }
                let all = bytes + (data ?? Data())
                guard let request = String(data: all, encoding: .utf8), request.contains("\r\n\r\n") else {
                    if !done && error == nil { self.receive(connection, bytes: all) }
                    return
                }
                let path = request.split(separator: " ").dropFirst().first.map(String.init) ?? "/"
                self.paths.append(path)
                if path == "/held" { self.held = connection; return }
                let missing = path == "/missing-image" || path == "/missing-frame"
                let body = path == "/resources"
                    ? "<title>resources-ok</title><img src='/missing-image'><iframe src='/missing-frame'></iframe>"
                    : "<title>fixture-ok</title><p>fixture body</p>"
                self.send(connection, status: missing ? 404 : self.status, body: body)
            }
        }
    }

    private func send(_ connection: NWConnection, status: Int, body: String) {
        let text = "HTTP/1.1 \(status) Fixture\r\nContent-Type: text/html\r\nContent-Length: \(body.utf8.count)\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n\(body)"
        connection.send(content: Data(text.utf8), completion: .contentProcessed { _ in connection.cancel() })
    }

    func releaseHeld() {
        if let held { send(held, status: 503, body: "<title>obsolete failure</title>"); self.held = nil }
    }

    func stop() { connections.forEach { $0.cancel() }; listener.cancel() }
}

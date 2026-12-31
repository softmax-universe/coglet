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

    func testHTTPFixtureReturnsWithANonZeroLoopbackPort() async throws {
        let server = try await HTTPFixture()
        defer { server.stop() }
        let url = server.url("/ready")
        XCTAssertEqual(url.host, "127.0.0.1")
        XCTAssertGreaterThan(try XCTUnwrap(url.port), 0)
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
        let defaults = UserDefaults.standard
        let saved = ["textScale", "appearance"].map { ($0, defaults.object(forKey: $0)) }
        defer { for (key, value) in saved { defaults.set(value, forKey: key) } }
        defaults.set(1.0, forKey: "textScale")
        defaults.set("System", forKey: "appearance")
        for dark in [false, true] {
            var retries = 0
            let text = "Unable to load page from a-long-but-valid-host.example (HTTP 503)"
            let size = NSSize(width: 320, height: 240)
            let host = NSHostingView(rootView: SurfaceFailureView(source: "web", message: text) { retries += 1 })
            let window = NSWindow(contentRect: NSRect(origin: .zero, size: size),
                                  styleMask: [.titled], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
            window.contentView = host
            window.setContentSize(size)
            defer { window.contentView = nil; window.close() }
            window.orderBack(nil)
            host.layoutSubtreeIfNeeded()
            let deadline = Date(timeIntervalSinceNow: 5)
            while find(SurfaceFailureControls.Controls.self, in: host) == nil, Date() < deadline {
                RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02))
            }
            let controls = try XCTUnwrap(find(SurfaceFailureControls.Controls.self, in: host))
            host.layoutSubtreeIfNeeded()
            controls.layoutSubtreeIfNeeded()

            XCTAssertEqual(host.bounds.size, size)
            XCTAssertTrue(host.bounds.insetBy(dx: -0.5, dy: -0.5).contains(controls.convert(controls.bounds, to: host)))
            let message = controls.message.convert(controls.message.bounds, to: controls)
            let button = controls.button.convert(controls.button.bounds, to: controls)
            for frame in [message, button] {
                XCTAssertTrue(controls.bounds.insetBy(dx: 15.5, dy: 15.5).contains(frame), "\(dark): \(frame)")
                XCTAssertGreaterThan(frame.height, 10)
            }
            XCTAssertFalse(message.intersects(button))
            XCTAssertGreaterThanOrEqual(button.width + 0.5, controls.button.intrinsicContentSize.width)
            // The long host wraps, and every line of it has room.
            let needed = try XCTUnwrap(controls.message.cell).cellSize(
                forBounds: NSRect(x: 0, y: 0, width: message.width, height: 10_000))
            XCTAssertGreaterThanOrEqual(message.height + 0.5, needed.height, "\(dark): \(message)")
            XCTAssertGreaterThan(message.height, 24)
            XCTAssertEqual(controls.message.stringValue, text)
            XCTAssertEqual(controls.button.title, "Try again")
            XCTAssertEqual(controls.message.accessibilityIdentifier(), "webFailureMessage")
            XCTAssertEqual(controls.button.accessibilityIdentifier(), "webFailureRetry")

            let bitmap = try XCTUnwrap(NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: Int(controls.bounds.width),
                pixelsHigh: Int(controls.bounds.height), bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true,
                isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
            bitmap.size = controls.bounds.size // Explicit 1x, even on a Retina runner.
            controls.cacheDisplay(in: controls.bounds, to: bitmap)
            let height = controls.bounds.height
            let background = try luminance(bitmap, NSPoint(x: 8, y: 8), height: height)
            XCTAssertEqual(background < 0.5, dark)
            XCTAssertGreaterThanOrEqual(
                try contrast(bitmap, in: message, against: background, height: height), 4.5, "message, dark: \(dark)")
            // Inside the bezel, left of the title.
            let bezel = try luminance(bitmap, NSPoint(x: button.minX + 9, y: button.midY), height: height)
            XCTAssertGreaterThanOrEqual(
                try contrast(bitmap, in: button.insetBy(dx: 10, dy: 8), against: bezel, height: height),
                4.5, "button, dark: \(dark)")

            controls.button.performClick(nil)
            XCTAssertEqual(retries, 1)
        }
    }

    private func find<T: NSView>(_ type: T.Type, in view: NSView) -> T? {
        (view as? T) ?? view.subviews.lazy.compactMap { self.find(type, in: $0) }.first
    }

    /// `point` is in the unflipped coordinates of the drawn view; bitmap rows count from the top.
    private func luminance(_ bitmap: NSBitmapImageRep, _ point: NSPoint, height: CGFloat) throws -> Double {
        let color = try XCTUnwrap(bitmap.colorAt(x: Int(point.x), y: Int(height - point.y))?.usingColorSpace(.sRGB))
        func linear(_ v: CGFloat) -> Double {
            v <= 0.04045 ? Double(v) / 12.92 : pow((Double(v) + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * linear(color.redComponent) + 0.7152 * linear(color.greenComponent) + 0.0722 * linear(color.blueComponent)
    }

    private func contrast(_ bitmap: NSBitmapImageRep, in rect: NSRect, against background: Double,
                          height: CGFloat) throws -> Double {
        var best = 1.0
        for y in stride(from: rect.minY.rounded(.up), to: rect.maxY, by: 1) {
            for x in stride(from: rect.minX.rounded(.up), to: rect.maxX, by: 1) {
                let pixel = try luminance(bitmap, NSPoint(x: x, y: y), height: height)
                best = max(best, (max(pixel, background) + 0.05) / (min(pixel, background) + 0.05))
            }
        }
        return best
    }
}

/// Real loopback HTTP, including HTML error bodies and a held response; no external service.
@MainActor
final class HTTPFixture {
    private let listener: NWListener
    private var connections: [NWConnection] = []
    private var readiness: Result<Void, Error>?
    private var stopped = false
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
        listener.stateUpdateHandler = { [weak self] state in
            Task { @MainActor in
                guard let self, !self.stopped else { return }
                switch state {
                case .ready:
                    // A non-nil port can still be zero before the listener is ready.
                    guard (self.listener.port?.rawValue ?? 0) > 0 else {
                        self.readiness = .failure(NSError(domain: "HTTPFixture", code: 1,
                            userInfo: [NSLocalizedDescriptionKey: "Listener ready without a bound port"]))
                        return
                    }
                    self.readiness = .success(())
                case .failed(let error): self.readiness = .failure(error)
                case .cancelled: self.readiness = .failure(CancellationError())
                default: break
                }
            }
        }
        listener.start(queue: .main)
        do {
            let deadline = Date().addingTimeInterval(3)
            while readiness == nil, Date() < deadline {
                try await Task.sleep(for: .milliseconds(10))
            }
            try Task.checkCancellation()
            guard let readiness else {
                throw NSError(domain: "HTTPFixture", code: 2,
                              userInfo: [NSLocalizedDescriptionKey: "Timed out waiting for listener readiness"])
            }
            try readiness.get()
            listener.stateUpdateHandler = nil
        } catch {
            stop()
            throw error
        }
    }

    func url(_ path: String) -> URL { URL(string: "http://127.0.0.1:\(listener.port!.rawValue)\(path)")! }

    private func accept(_ connection: NWConnection) {
        guard !stopped else { connection.cancel(); return }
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

    func stop() {
        stopped = true
        listener.stateUpdateHandler = nil
        listener.newConnectionHandler = nil
        connections.forEach { $0.cancel() }
        connections.removeAll()
        held = nil
        listener.cancel()
    }
}

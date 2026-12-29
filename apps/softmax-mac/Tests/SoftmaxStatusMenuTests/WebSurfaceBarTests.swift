import AppKit
import SoftmaxCore
import SwiftUI
import WebKit
import XCTest
@testable import Softmax

/// The bar above a web page: Back, the current host and Open in Browser.
@MainActor
final class WebSurfaceBarTests: XCTestCase {
    private typealias Bar = WebSurfaceBarControls.Bar
    private var opened: [URL] = []

    private func waitUntil(_ condition: () -> Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
        let deadline = Date().addingTimeInterval(8)
        while !condition(), Date() < deadline { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertTrue(condition(), file: file, line: line)
    }

    private func makeWeb(folders: [URL] = []) -> (WebSurfaceCoordinator, WKWebView) {
        let owner = WebSurfaceCoordinator(policy: DisplayURLPolicy(allowedFolders: folders)) { self.opened.append($0) }
        let web = WKWebView(frame: NSRect(x: 0, y: 0, width: 320, height: 240),
                            configuration: WebSurfaceCoordinator.makeConfiguration())
        owner.webView = web
        web.navigationDelegate = owner
        return (owner, web)
    }

    private func load(_ url: URL, _ owner: WebSurfaceCoordinator, _ web: WKWebView) async throws {
        owner.load(url)
        try await waitUntil { owner.committedURL == url && !web.isLoading }
    }

    func testBackReturnsToThePreviousPageAndOpenHandsOverTheCurrentOne() async throws {
        let server = try await HTTPFixture()
        defer { server.stop() }
        let (owner, web) = makeWeb()
        defer { web.stopLoading(); web.navigationDelegate = nil }
        try await load(server.url("/first"), owner, web)
        XCTAssertFalse(owner.canGoBack)
        try await load(server.url("/second?q=1"), owner, web)
        try await waitUntil { owner.canGoBack }
        XCTAssertTrue(opened.isEmpty, "only a click opens")
        owner.openInBrowser()
        XCTAssertEqual(opened, [server.url("/second?q=1")])
        owner.goBack()
        try await waitUntil { owner.committedURL == server.url("/first") && !web.isLoading && !owner.canGoBack }
        owner.openInBrowser()
        XCTAssertEqual(opened.last, server.url("/first"))
        _ = try await web.evaluateJavaScript("history.pushState({}, '', '/pushed'); 1")
        try await waitUntil { web.url == server.url("/pushed") && owner.canGoBack }
        owner.openInBrowser()
        XCTAssertEqual(opened.last, server.url("/pushed"))
    }

    func testBackUncoversThePageBehindAFailedLoad() async throws {
        let server = try await HTTPFixture()
        defer { server.stop() }
        let (owner, web) = makeWeb()
        defer { web.stopLoading(); web.navigationDelegate = nil }
        try await load(server.url("/first"), owner, web)
        server.status = 404
        owner.load(server.url("/missing"))
        try await waitUntil { owner.failure != nil && !web.isLoading }
        XCTAssertTrue(owner.canGoBack)
        XCTAssertEqual(owner.currentURL, server.url("/missing"))
        owner.goBack()
        XCTAssertNil(owner.failure)
        XCTAssertFalse(owner.canGoBack)
        XCTAssertEqual(owner.currentURL, server.url("/first"))
    }

    func testFilePagesAreNeverOpenedAndAreNoBackFromAWebPage() async throws {
        let server = try await HTTPFixture()
        defer { server.stop() }
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let file = folder.appendingPathComponent("page.html")
        try Data("<title>file</title>".utf8).write(to: file)
        let (owner, web) = makeWeb(folders: [folder])
        defer { web.stopLoading(); web.navigationDelegate = nil }
        owner.load(file)
        try await waitUntil { web.title == "file" && !web.isLoading }
        owner.openInBrowser()
        XCTAssertTrue(opened.isEmpty)
        XCTAssertNil(WebSurfaceCoordinator.browserURL(for: file, policy: owner.policy), "no button for a file")
        try await load(server.url("/web"), owner, web)
        try await waitUntil { web.canGoBack }
        XCTAssertFalse(owner.canGoBack, "a web page never leads back to a file")
    }

    func testBarAtMinimumSizeFollowsTextSizeAndAppearance() throws {
        let defaults = UserDefaults.standard
        let saved = ["textScale", "appearance"].map { ($0, defaults.object(forKey: $0)) }
        defer { for (key, value) in saved { defaults.set(value, forKey: key) } }
        // A loopback port nothing listens on: no request leaves the Mac.
        let url = URL(string: "http://127.0.0.1:59999/path")!
        for appearance in ["Light", "Dark"] {
            var heights: [CGFloat] = []
            for scale in [1.0, 1.6] {
                let label = "\(appearance) \(scale)"
                defaults.set(scale, forKey: "textScale")
                defaults.set(appearance, forKey: "appearance")
                opened = []
                let view = WebSurfaceView(url: url, policy: DisplayURLPolicy(allowedFolders: [])) { self.opened.append($0) }
                let host = NSHostingView(rootView: view)
                host.sizingOptions = []
                let size = NSSize(width: 320, height: 240)
                let window = NSWindow(contentRect: NSRect(origin: .zero, size: size),
                                      styleMask: [.titled], backing: .buffered, defer: false)
                window.isReleasedWhenClosed = false
                window.appearance = NSAppearance(named: appearance == "Dark" ? .aqua : .darkAqua)
                window.contentView = host
                window.setContentSize(size)
                defer { window.contentView = nil; window.close() }
                window.orderBack(nil)
                let deadline = Date(timeIntervalSinceNow: 10)
                // The notice shows that the load has started and failed.
                while !hasNotice(host), Date() < deadline {
                    RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02))
                }
                let bar = try XCTUnwrap(find(in: host))
                host.layoutSubtreeIfNeeded()
                bar.layoutSubtreeIfNeeded()
                XCTAssertTrue(host.bounds.insetBy(dx: -0.5, dy: -0.5).contains(bar.convert(bar.bounds, to: host)), label)
                XCTAssertEqual(bar.bounds.width, 320, label)
                XCTAssertFalse(bar.backButton.isEnabled, label)
                XCTAssertFalse(bar.openButton.isHidden, label)
                XCTAssertEqual(bar.addressLabel.stringValue, "127.0.0.1", label)
                try assertFits(bar, label: label)
                try assertContrast(bar, buttons: [bar.openButton], dark: appearance == "Dark", label: label)
                heights.append(bar.bounds.height)
                bar.backButton.performClick(nil)
                XCTAssertTrue(opened.isEmpty, label)
                bar.openButton.performClick(nil)
                XCTAssertEqual(opened, [url], label)

                // With history, and with a host too long for any row.
                let long = String(repeating: "another-long-label.", count: 8) + "example.com"
                bar.show(address: long, canGoBack: true, canOpen: true, textScale: scale, appearance: appearance)
                bar.setFrameSize(NSSize(width: 320, height: bar.height(width: 320)))
                bar.layoutSubtreeIfNeeded()
                try assertFits(bar, label: label)
                try assertContrast(bar, buttons: [bar.backButton, bar.openButton], dark: appearance == "Dark",
                                   label: label)

                // A file page has no Open in Browser.
                bar.show(address: "page.html", canGoBack: true, canOpen: false, textScale: scale, appearance: appearance)
                bar.setFrameSize(NSSize(width: 320, height: bar.height(width: 320)))
                bar.layoutSubtreeIfNeeded()
                XCTAssertTrue(bar.openButton.isHidden, label)
                try assertFits(bar, label: label)
            }
            XCTAssertGreaterThan(heights[1], heights[0], appearance)
        }
    }

    private func assertFits(_ bar: Bar, label: String) throws {
        let controls = [bar.backButton, bar.addressLabel, bar.openButton].filter { !$0.isHidden }
        for (index, control) in controls.enumerated() {
            XCTAssertTrue(bar.bounds.insetBy(dx: 7.5, dy: 7.5).contains(control.frame), "\(label): \(control.frame)")
            for other in controls.dropFirst(index + 1) {
                XCTAssertFalse(control.frame.intersects(other.frame), "\(label): \(control.frame) \(other.frame)")
            }
        }
        for button in [bar.backButton, bar.openButton] where !button.isHidden {
            let title = try XCTUnwrap(button.cell).cellSize
            XCTAssertGreaterThanOrEqual(button.frame.width + 0.5, title.width, label)
            XCTAssertGreaterThanOrEqual(button.frame.height + 0.5, title.height, label)
        }
        let font = try XCTUnwrap(bar.addressLabel.font)
        let line = NSLayoutManager().defaultLineHeight(for: font)
        XCTAssertGreaterThanOrEqual(bar.addressLabel.frame.height + 0.5, line, label)
    }

    /// One pixel per point, whatever the display of the host.
    private func assertContrast(_ bar: Bar, buttons: [NSButton], dark: Bool, label: String) throws {
        let size = bar.bounds.size
        let bitmap = try XCTUnwrap(NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: Int(size.width), pixelsHigh: Int(size.height),
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
        bitmap.size = size
        bar.cacheDisplay(in: bar.bounds, to: bitmap)
        func luminance(_ x: CGFloat, _ y: CGFloat) throws -> Double {
            let color = try XCTUnwrap(bitmap.colorAt(x: Int(x), y: Int(size.height - y))?.usingColorSpace(.sRGB))
            func linear(_ value: CGFloat) -> Double {
                value <= 0.04045 ? Double(value) / 12.92 : pow((Double(value) + 0.055) / 1.055, 2.4)
            }
            return 0.2126 * linear(color.redComponent) + 0.7152 * linear(color.greenComponent)
                + 0.0722 * linear(color.blueComponent)
        }
        func contrast(_ rect: NSRect, against background: Double) throws -> Double {
            var best = 1.0
            for y in stride(from: rect.minY.rounded(.up), to: rect.maxY, by: 1) {
                for x in stride(from: rect.minX.rounded(.up), to: rect.maxX, by: 1) {
                    let pixel = try luminance(x, y)
                    best = max(best, (max(pixel, background) + 0.05) / (min(pixel, background) + 0.05))
                }
            }
            return best
        }
        let background = try luminance(3, size.height - 3)
        XCTAssertEqual(background < 0.5, dark, label)
        XCTAssertGreaterThanOrEqual(try contrast(bar.addressLabel.frame, against: background), 4.5, label)
        for button in buttons {
            // Inside the bezel, left of the title.
            let bezel = try luminance(button.frame.minX + 9, button.frame.midY)
            XCTAssertGreaterThanOrEqual(
                try contrast(button.frame.insetBy(dx: 10, dy: 6), against: bezel), 4.5, "\(label) \(button.title)")
        }
    }

    private func hasNotice(_ view: NSView) -> Bool {
        view is SurfaceFailureControls.Controls || view.subviews.contains { hasNotice($0) }
    }

    private func find(in view: NSView) -> Bar? {
        (view as? Bar) ?? view.subviews.lazy.compactMap { self.find(in: $0) }.first
    }
}

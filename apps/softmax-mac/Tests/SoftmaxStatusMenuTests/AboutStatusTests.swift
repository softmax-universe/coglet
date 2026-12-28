import AppKit
import SwiftUI
import SoftmaxRuntime
import XCTest
@testable import SoftmaxCore
@testable import Softmax

@MainActor
private final class AboutStore: HubStore {
    func loadKey() throws -> Data? { Data(repeating: 1, count: 32) }
    func saveKey(_ value: Data) throws { XCTFail("Unexpected identity write") }
    func deleteKey() throws { XCTFail("Unexpected identity deletion") }
    func loadHub() throws -> HubPairing? { nil }
    func saveHub(_ value: HubPairing?) throws { XCTFail("Managed pairing must not be persisted") }
}

@MainActor
private final class AboutHubLink: HubLink {
    private var event: ((HubLinkEvent) -> Void)?
    func start(key: Data, event: @escaping (HubLinkEvent) -> Void) throws {
        self.event = event
        event(.ready(device: String(repeating: "b", count: 64)))
    }
    func connect(_ pairing: HubPairing) throws { event?(.connected) }
    func stop() { event = nil }
}

/// The About window shows, and copies for support reports, the real router and runtime state.
@MainActor
final class AboutStatusTests: XCTestCase {
    private func connectedRouter() throws -> HubConnection {
        let connection = HubConnection(account: HubAccount(store: AboutStore()), link: AboutHubLink())
        connection.setLocalManagedPairing(try HubPairing.parse("""
            {"name":"Private router name","hub":"\(String(repeating: "a", count: 64))","addresses":[]}
            """))
        connection.start()
        return connection
    }

    private func copied(_ view: AboutView) throws -> String? {
        let pasteboard = NSPasteboard.withUniqueName()
        defer { pasteboard.releaseGlobally() }
        try view.copyInformation(to: pasteboard)
        return pasteboard.string(forType: .string)
    }

    /// Synchronous, so that async tests can let SwiftUI apply a change.
    private func pixels(_ host: NSView) throws -> Data {
        RunLoop.current.run(until: Date().addingTimeInterval(0.2))
        host.layoutSubtreeIfNeeded()
        let bitmap = try XCTUnwrap(host.bitmapImageRepForCachingDisplay(in: host.bounds))
        host.cacheDisplay(in: host.bounds, to: bitmap)
        return try XCTUnwrap(bitmap.representation(using: .png, properties: [:]))
    }

    func testRunningAndStoppedRuntimeReadDifferently() {
        let running = AboutView.status(runtime: .running, router: "Router connected")
        let stopped = AboutView.status(runtime: .stopped, router: "Router connected")
        XCTAssertEqual(running, "Runtime: running\nRouter connected")
        XCTAssertEqual(stopped, "Runtime: stopped\nRouter connected")
    }

    func testOpenViewFollowsRouterAndCopiesWhatItShows() throws {
        let connection = try connectedRouter()
        defer { connection.stop() }
        let model = ShellModel(testing: true, testingHubConnection: connection)
        defer { model.shutdownOverlayIfInitialized() }
        connection.changed = { [weak model, weak connection] in model?.hubConnectionChanged(connection) }
        let view = AboutView(model: model)
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 420, height: 200),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        let host = NSHostingView(rootView: view.informationView.frame(width: 420, height: 200))
        window.contentView = host
        window.orderBack(nil)
        defer { window.contentView = nil; window.close() }

        let online = view.information
        XCTAssertTrue(online.hasSuffix("\nRuntime: stopped\nRouter connected"), online)
        XCTAssertFalse(online.contains("Private router name"))
        XCTAssertEqual(try copied(view), online)
        let shownOnline = try pixels(host)

        connection.stop()
        let offline = view.information
        XCTAssertTrue(offline.hasSuffix("\nRuntime: stopped\nRouter offline"), offline)
        XCTAssertNotEqual(offline, online)
        XCTAssertEqual(try copied(view), offline)
        XCTAssertNotEqual(try pixels(host), shownOnline, "the open view must follow the router")
    }

    /// An empty runtime directory makes a boot fail, which changes the runtime without a router change.
    func testOpenViewFollowsRuntimeWithoutErrorText() async throws {
        let directory = URL(fileURLWithPath: NSTemporaryDirectory())
            .appendingPathComponent("ab-" + UUID().uuidString.prefix(8))
        defer { try? FileManager.default.removeItem(at: directory) }
        let runtime = RuntimeHost(directory: directory)
        let model = ShellModel(testing: true, testingRuntime: runtime)
        defer { model.shutdownOverlayIfInitialized() }
        let view = AboutView(model: model)
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 420, height: 200),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        let host = NSHostingView(rootView: view.informationView.frame(width: 420, height: 200))
        window.contentView = host
        window.orderBack(nil)
        defer { window.contentView = nil; window.close() }
        let shownStopped = try pixels(host)

        await runtime.restart()
        XCTAssertEqual(runtime.state, .error)
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertTrue(view.information.hasSuffix("\nRuntime: error\nRouter offline"), view.information)
        XCTAssertEqual(try copied(view), view.information)
        XCTAssertNotEqual(try pixels(host), shownStopped, "the open view must follow the runtime")
    }

    func testFullAboutWindowFitsAtTheLargestTextSize() throws {
        let model = ShellModel(testing: true)
        defer { model.shutdownOverlayIfInitialized() }
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 420, height: 420),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        let host = NSHostingView(rootView: AboutView(model: model)
            .environment(\.softmaxTextScale, 1.6))
        window.contentView = host
        window.orderBack(nil)
        defer { window.contentView = nil; window.close() }
        _ = try pixels(host)
        XCTAssertEqual(host.bounds.width, 420, accuracy: 1)
        XCTAssertEqual(host.bounds.height, 420, accuracy: 1)
        // Vertical overflow is deliberately scrollable; horizontal overflow is not.
        func checkScrollContent(_ view: NSView) {
            if let scroll = view as? NSScrollView, let document = scroll.documentView {
                XCTAssertLessThanOrEqual(document.bounds.width, scroll.contentView.bounds.width + 1)
            }
            view.subviews.forEach(checkScrollContent)
        }
        checkScrollContent(host)
    }

    /// The window scrolls vertically, so only a line wider than its content area could be clipped.
    /// The release line above the status may wrap, as before.
    func testStatusLinesFitTheAboutWindowAtTheLargestTextSize() {
        for runtime in [RuntimeState.running, .stopped, .error] {
            for router in ["Router connected", "Router connecting…", "Router offline"] {
                let host = NSHostingView(rootView: Text(AboutView.status(runtime: runtime, router: router))
                    .fixedSize()
                    .modifier(SoftmaxTheme())
                    .environment(\.softmaxTextScale, 1.6))
                XCTAssertGreaterThan(host.fittingSize.width, 0)
                XCTAssertLessThanOrEqual(host.fittingSize.width, 420 - 2 * SoftmaxDesignTokens.spacing[4])
            }
        }
    }
}

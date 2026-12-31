import AppKit
import SwiftUI
import WebKit
import XCTest
import SoftmaxCore
@testable import Softmax

@MainActor final class LiveUIRecoveryTests: XCTestCase {
    private let html = """
        <script>addEventListener('softmax:state',()=>softmax.emit('state',{version:softmax.state.version}));</script>
        """

    private func rules() async throws -> WKContentRuleList {
        try await withCheckedThrowingContinuation { continuation in
            WKContentRuleListStore.default().compileContentRuleList(forIdentifier: "live-ui-recovery-test",
                encodedContentRuleList: #"[{"trigger":{"url-filter":".*"},"action":{"type":"block"}}]"#) { rules, error in
                if let rules { continuation.resume(returning: rules) }
                else { continuation.resume(throwing: error ?? NSError(domain: "test", code: 1)) }
            }
        }
    }

    func testCompilationFailureRetryAndLateCompletionAfterClose() async throws {
        _ = NSApplication.shared
        let compiled = try await rules()
        var callbacks: [(@MainActor (WKContentRuleList?) -> Void)] = []
        let session = LiveUISession(ui: DisplayLiveUI(html: html, state: try DisplayUIState(["version": 1])),
                                    compileRules: { callbacks.append($0) })
        let host = NSHostingView(rootView: LiveUISurfaceView(session: session))
        let window = present(host)
        defer { session.release(); window.contentView = nil; window.close() }
        _ = session.makeWebView()
        XCTAssertEqual(session.phase, .loading)
        callbacks[0](nil)
        XCTAssertEqual(session.phase, .failed)
        let settled1 = await wait { self.find(SurfaceFailureControls.Controls.self, in: host) != nil }
        XCTAssertTrue(settled1)
        let controls = try XCTUnwrap(find(SurfaceFailureControls.Controls.self, in: host))
        XCTAssertEqual(controls.message.stringValue, "Unable to load Interactive UI")
        XCTAssertEqual(controls.button.accessibilityIdentifier(), "live-ui.try-again")
        let old = try XCTUnwrap(session.webView)
        XCTAssertTrue(session.update(try DisplayUIState(["version": 2])))
        var versions: [Int] = []
        session.configure { versions.append($0.payload.object["version"] as? Int ?? -1) }
        controls.button.performClick(nil)
        XCTAssertEqual(callbacks.count, 2)
        callbacks[0](compiled) // An old successful compilation cannot start the retired view.
        XCTAssertFalse(old.isLoading)
        XCTAssertEqual(session.phase, .loading)
        callbacks[1](compiled)
        let settled2 = await wait { versions == [2] && session.phase == .ready }
        XCTAssertTrue(settled2)
        XCTAssertTrue(window.contentView === host)
        XCTAssertFalse(session.webView === old)
        let settled3 = await wait { self.find(SurfaceFailureControls.Controls.self, in: host) == nil }
        XCTAssertTrue(settled3)
        session.release()
        callbacks[1](compiled)
        session.retry()
        _ = session.makeWebView()
        XCTAssertNil(session.webView)
        XCTAssertEqual(session.phase, .closed)
        XCTAssertFalse(session.update(try DisplayUIState(["version": 3])))
        XCTAssertEqual(versions, [2])
    }

    func testCloseWhileCompilationIsPendingCannotReviveSession() async throws {
        _ = NSApplication.shared
        let compiled = try await rules()
        var completion: (@MainActor (WKContentRuleList?) -> Void)?
        let session = LiveUISession(ui: DisplayLiveUI(html: html, state: try DisplayUIState([:])),
                                    compileRules: { completion = $0 })
        let old = session.makeWebView()
        session.release()
        completion?(compiled)
        session.webViewWebContentProcessDidTerminate(old)
        session.retry()
        XCTAssertEqual(session.phase, .closed)
        XCTAssertNil(session.webView)
        XCTAssertFalse(old.isLoading)
        XCTAssertEqual(session.receivedMessageCount, 0)
    }

    func testBothNavigationFailuresAndProcessTerminationRecoverLatestState() async throws {
        _ = NSApplication.shared
        for failure in 0..<3 {
            let session = LiveUISession(ui: DisplayLiveUI(html: html, state: try DisplayUIState(["version": 1])))
            let host = NSHostingView(rootView: LiveUISurfaceView(session: session))
            let window = present(host)
            defer { session.release(); window.contentView = nil; window.close() }
            var versions: [Int] = []
            session.configure { versions.append($0.payload.object["version"] as? Int ?? -1) }
            let old = session.makeWebView()
            let settled4 = await wait { versions == [1] }
            XCTAssertTrue(settled4)
            // Capture the actual admitted navigation, not a synthetic unrelated navigation.
            if failure == 0 {
                session.webView(old, didFailProvisionalNavigation: session.navigation, withError: URLError(.cannotLoadFromNetwork))
            } else if failure == 1 {
                session.webView(old, didFail: session.navigation, withError: URLError(.cannotLoadFromNetwork))
            } else { session.webViewWebContentProcessDidTerminate(old) }
            XCTAssertEqual(session.phase, .failed)
            let settled5 = await wait { self.find(SurfaceFailureControls.Controls.self, in: host) != nil }
            XCTAssertTrue(settled5)
            XCTAssertTrue(session.update(try DisplayUIState(["version": 7])))
            session.retry()
            // All these old-view callbacks must be harmless, including late termination.
            session.webViewWebContentProcessDidTerminate(old)
            session.webView(old, didFail: nil, withError: URLError(.cancelled))
            let settled6 = await wait { versions == [1, 7] && session.phase == .ready }
            XCTAssertTrue(settled6)
            let count = session.receivedMessageCount
            // Old page has its handler removed: a direct isolated-world send must not reach native.
            _ = try? await old.callAsyncJavaScript(
                "window.webkit?.messageHandlers?.liveUI?.postMessage({ready:true})", arguments: [:],
                in: nil, in: WKContentWorld.world(name: "SoftmaxLiveUIBridge"))
            XCTAssertEqual(session.receivedMessageCount, count)
            session.release()
            session.webViewWebContentProcessDidTerminate(old)
            XCTAssertEqual(session.phase, .closed)
            XCTAssertEqual(versions, [1, 7])
        }
    }

    func testFailureGeometryAndContrastAtAllSettingsSizes() async throws {
        _ = NSApplication.shared
        for appearance in ["Light", "Dark"] {
            var priorHeight: CGFloat = 0
            for scale in [1.0, 1.3, 1.6] {
                let suite = "LiveUIRecoveryTests.\(UUID().uuidString)"
                let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
                defaults.set(appearance, forKey: "appearance")
                defaults.set(scale, forKey: "textScale")
                defer { defaults.removePersistentDomain(forName: suite) }
                let session = LiveUISession(ui: DisplayLiveUI(html: html, state: try DisplayUIState([:])),
                                            compileRules: { $0(nil) })
                let host = NSHostingView(rootView: LiveUISurfaceView(session: session).defaultAppStorage(defaults))
                let window = present(host)
                defer { session.release(); window.contentView = nil; window.close() }
                let settled7 = await wait { self.find(SurfaceFailureControls.Controls.self, in: host) != nil }
                XCTAssertTrue(settled7)
                host.layoutSubtreeIfNeeded()
                let controls = try XCTUnwrap(find(SurfaceFailureControls.Controls.self, in: host))
                controls.layoutSubtreeIfNeeded()
                XCTAssertEqual(host.bounds.size, NSSize(width: 320, height: 240))
                XCTAssertTrue(host.bounds.contains(controls.convert(controls.bounds, to: host)))
                let message = controls.message.convert(controls.message.bounds, to: controls)
                let button = controls.button.frame
                for frame in [message, button] {
                    XCTAssertTrue(controls.bounds.insetBy(dx: 15, dy: 15).contains(frame))
                }
                XCTAssertFalse(message.intersects(button))
                XCTAssertGreaterThanOrEqual(button.width, controls.button.cell!.cellSize.width)
                XCTAssertGreaterThan(button.height, priorHeight)
                priorHeight = button.height
                let bitmap = try XCTUnwrap(NSBitmapImageRep(bitmapDataPlanes: nil,
                    pixelsWide: 320, pixelsHigh: 240, bitsPerSample: 8, samplesPerPixel: 4,
                    hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
                bitmap.size = controls.bounds.size
                controls.cacheDisplay(in: controls.bounds, to: bitmap)
                let background = try luminance(bitmap, NSPoint(x: 8, y: 8))
                XCTAssertEqual(background < 0.5, appearance == "Dark")
                XCTAssertGreaterThanOrEqual(try contrast(bitmap, message, background), 4.5)
                let bezel = try luminance(bitmap, NSPoint(x: button.minX + 9, y: button.midY))
                XCTAssertGreaterThanOrEqual(try contrast(bitmap, button.insetBy(dx: 10, dy: 8), bezel), 4.5)
            }
        }
    }

    private func present(_ host: NSView) -> NSWindow {
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 320, height: 240),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = host
        window.orderFront(nil)
        return window
    }
    private func wait(_ condition: () -> Bool) async -> Bool {
        for _ in 0..<100 {
            if condition() { return true }
            try? await Task.sleep(nanoseconds: 50_000_000)
        }
        return condition()
    }
    private func find<T: NSView>(_ type: T.Type, in view: NSView) -> T? {
        (view as? T) ?? view.subviews.lazy.compactMap { self.find(type, in: $0) }.first
    }
    private func luminance(_ bitmap: NSBitmapImageRep, _ point: NSPoint) throws -> Double {
        let color = try XCTUnwrap(bitmap.colorAt(x: Int(point.x), y: Int(240 - point.y))?.usingColorSpace(.sRGB))
        func linear(_ v: CGFloat) -> Double {
            v <= 0.04045 ? Double(v) / 12.92 : pow((Double(v) + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * linear(color.redComponent) + 0.7152 * linear(color.greenComponent) + 0.0722 * linear(color.blueComponent)
    }
    private func contrast(_ bitmap: NSBitmapImageRep, _ rect: NSRect, _ background: Double) throws -> Double {
        var best = 1.0
        for y in stride(from: ceil(rect.minY), to: rect.maxY, by: 1) {
            for x in stride(from: ceil(rect.minX), to: rect.maxX, by: 1) {
                let pixel = try luminance(bitmap, NSPoint(x: x, y: y))
                best = max(best, (max(pixel, background) + 0.05) / (min(pixel, background) + 0.05))
            }
        }
        return best
    }
}

import AppKit
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

@MainActor
final class SettingsAccountLayoutTests: XCTestCase {
    private final class SignedInKeychain: HubKeychain {
        func read(service: String) throws -> Data? { Data("layout-fixture".utf8) }
        func add(_ data: Data, service: String, accessibility: HubKeyAccessibility) throws {}
        func delete(service: String) throws {}
    }

    /// The signed-out UI route test cannot cover the reported Sign out button.
    /// Render the real signed-in row with a memory-only account and no requests.
    func testSignedInSpotifyRowFitsSettingsDetailAtDefaultAndWiderWidths() throws {
        let suite = "SettingsAccountLayoutTests." + UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let account = SpotifyAccount(keychain: SignedInKeychain(), defaults: defaults,
                                     send: { _ in throw URLError(.notConnectedToInternet) })
        XCTAssertTrue(account.signedIn)
        let flow = SpotifySignInFlow(account: account, openPage: { _ in XCTFail("No browser") })
        let model = ShellModel(testing: true)
        for width: CGFloat in [760, 1000] {
            var controlFrame: CGRect?
            var contentFrame: CGRect?
            let row = SpotifyAccountRow(account: account, flow: flow, registry: model.appControls,
                                       failure: model.appControlFailure,
                                       signOutFrameChanged: { controlFrame = $0 })
            let host = NSHostingView(rootView: row.padding(20).modifier(SoftmaxTheme())
                .onGeometryChange(for: CGRect.self) { proxy in
                    proxy.frame(in: .global)
                } action: { contentFrame = $0 })
            // A wrapping row's ideal width is one unwrapped line. Do not let
            // that ideal grow the window past the detail width.
            host.sizingOptions = []
            let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: width - 181, height: 240),
                                  styleMask: [.titled], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            window.contentView = host
            defer { window.contentView = nil; window.close() }
            host.layoutSubtreeIfNeeded()
            // Geometry callbacks are delivered after SwiftUI's layout pass.
            // No AX tree, visibility, or private NSButton backing is required.
            let deadline = Date(timeIntervalSinceNow: 2)
            while (controlFrame == nil || contentFrame == nil), Date() < deadline {
                RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02))
                host.layoutSubtreeIfNeeded()
            }
            let frame = try XCTUnwrap(controlFrame, "Sign out geometry at window width \(width)")
            let bounds = try XCTUnwrap(contentFrame, "Settings detail geometry")
            // Offered the detail width, the row must not ask for more.
            let needed = NSHostingController(rootView: row.padding(20).modifier(SoftmaxTheme()))
                .sizeThatFits(in: CGSize(width: width - 181, height: 1000))
            XCTAssertLessThanOrEqual(needed.width, width - 181 + 0.5)
            // Both are measured in the same SwiftUI global coordinate space.
            // Verify the measured root really is the window content viewport,
            // not an overflowing ideal-size row that would mask the regression.
            XCTAssertEqual(bounds.width, host.bounds.width, accuracy: 0.5)
            XCTAssertEqual(bounds.width, width - 181, accuracy: 0.5)
            XCTAssertGreaterThan(frame.width, 0)
            XCTAssertGreaterThan(frame.height, 0)
            XCTAssertGreaterThan(frame.minX, bounds.minX)
            XCTAssertLessThan(frame.maxX, bounds.maxX)
            XCTAssertGreaterThanOrEqual(frame.minY, bounds.minY)
            XCTAssertLessThanOrEqual(frame.maxY, bounds.maxY)
        }
    }
}

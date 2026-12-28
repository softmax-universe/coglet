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
        let flow = SpotifySignInFlow(account: account, openPage: { _ in XCTFail("No browser") })
        let model = ShellModel(testing: true)
        for width: CGFloat in [760, 1000] {
            let row = SpotifyAccountRow(account: account, flow: flow, registry: model.appControls,
                                       failure: model.appControlFailure)
            let host = NSHostingView(rootView: row.padding(20).modifier(SoftmaxTheme()))
            let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: width - 197, height: 240),
                                  styleMask: [.titled], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            window.contentView = host
            defer { window.contentView = nil; window.close() }
            host.layoutSubtreeIfNeeded()
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.2))
            host.layoutSubtreeIfNeeded()
            XCTAssertLessThanOrEqual(host.fittingSize.width, width - 197)
            // SwiftUI can draw a Button without an NSButton subview. Inspect
            // its public accessibility element instead of its implementation.
            var buttons: [any NSAccessibilityProtocol] = []
            func visit(_ element: any NSAccessibilityProtocol) {
                if element.accessibilityRole() == .button { buttons.append(element) }
                for child in element.accessibilityChildren() ?? [] {
                    if let accessible = child as? any NSAccessibilityProtocol { visit(accessible) }
                }
            }
            visit(host)
            let signOut = try XCTUnwrap(buttons.first {
                $0.accessibilityLabel() == "Sign out" || $0.accessibilityTitle() == "Sign out"
                    || $0.accessibilityLabel() == "Sign out of Spotify"
            })
            // Accessibility frames use screen coordinates, including for
            // SwiftUI's virtual elements. Keep both rectangles in that space.
            let frame = signOut.accessibilityFrame()
            let bounds = window.convertToScreen(host.convert(host.bounds, to: nil))
            XCTAssertGreaterThan(frame.width, 0)
            XCTAssertGreaterThan(frame.height, 0)
            XCTAssertGreaterThan(frame.minX, bounds.minX)
            XCTAssertLessThan(frame.maxX, bounds.maxX)
        }
    }
}

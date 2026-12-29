import AppKit
import CogletTypes
import SoftmaxAppSurface
import SwiftUI
import XCTest
@testable import Softmax

@MainActor
final class CogentSharingTests: XCTestCase {
    func testTheTextSaysWhereConversationsGoAndThatTheyStay() {
        for availability in CogentSharingRow.Availability.allCases {
            let text = CogentSharingRow.subtitle(availability)
            XCTAssertTrue(text.contains("Cogora keeps them and can\u{2019}t delete them yet."))
            XCTAssertEqual(text.contains("cloudflared"), availability == .noCloudflared)
        }
    }

    func testACogentCannotTurnSharingOn() async throws {
        let suite = "cogent-sharing-" + UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let registry = ControlRegistry(revision: 0, interactionAllowed: { _ in true }) { _ in "connectedapps" }
        var changes = 0
        let row = CogentSharingRow(connection: CogentConnection(), availability: .ready, registry: registry,
                                   failure: { XCTFail("Registration failed: \($0)") }, changed: { changes += 1 })
            .defaultAppStorage(defaults)
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 700, height: 200),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: row)
        window.orderBack(nil)
        defer { window.contentView = nil; window.close() }
        for _ in 0..<100 where registry.registrationInventory().isEmpty {
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTAssertEqual(registry.registrationInventory().map(\.id), ["settings.connections.share_conversation"])

        let turnOn: CBORValue = .map([.init("control", .text("settings.connections.share_conversation")),
            .init("verb", .text("toggle")), .init("value", .boolean(true)), .init("window", .text("settings"))])
        XCTAssertThrowsError(try registry.perform(registry.prepare(turnOn, sensitive: true), authorized: { true })) {
            XCTAssertEqual($0 as? ControlRegistryFailure, .unsupported)
        }
        XCTAssertFalse(defaults.bool(forKey: CogentHubSupervisor.shareConversation))
        XCTAssertEqual(changes, 0)
    }
}

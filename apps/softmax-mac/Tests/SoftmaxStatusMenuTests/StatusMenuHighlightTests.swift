import AppKit
import XCTest
@testable import Softmax

final class StatusMenuHighlightTests: XCTestCase {
    @MainActor
    func testHighlightProbeFollowsNativeDelegateAndClearsOnClose() throws {
        let owner = SoftmaxStatusMenu(model: ShellModel(testing: true), summonCoglet: {},
            settings: {}, about: {}, quit: {}, searchCommands: {}, dismissOverlay: {})
        defer { owner.removeSnapshotStatusItem() }
        let menu = owner.testMenu
        let commands = try XCTUnwrap(menu.items.first { $0.identifier?.rawValue == "menu.commands" })
        let chat = try XCTUnwrap(menu.items.first { $0.identifier?.rawValue == "menu.type_to_babybear" })
        XCTAssertNil(owner.highlightedID)
        owner.menu(menu, willHighlight: commands)
        XCTAssertEqual(owner.highlightedID, "menu.commands")
        owner.menu(NSMenu(), willHighlight: chat)
        XCTAssertEqual(owner.highlightedID, "menu.commands", "another menu cannot change the witness")
        owner.menu(menu, willHighlight: chat)
        XCTAssertEqual(owner.highlightedID, "menu.type_to_babybear")
        owner.menu(menu, willHighlight: nil)
        XCTAssertNil(owner.highlightedID, "do not retain the last highlight after pointer exit")
        owner.menu(menu, willHighlight: commands)
        owner.menuDidClose(menu)
        XCTAssertNil(owner.highlightedID, "closing retires even without a final nil callback")
        owner.menuWillOpen(menu)
        XCTAssertNil(owner.highlightedID, "reopening must not reuse an old highlight")
        owner.menuDidClose(menu)
    }
}

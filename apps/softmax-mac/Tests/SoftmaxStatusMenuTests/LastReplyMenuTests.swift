import AppKit
import XCTest
import SoftmaxAppSurface
@testable import SoftmaxCore
@testable import Softmax

@MainActor
final class LastReplyMenuTests: XCTestCase {
    func testBabybearMenuOffersTheLastReplyOnlyWhenThereIsOne() throws {
        let model = ShellModel(testing: true)
        let face = FacePanelController(shell: model)
        let button = try XCTUnwrap(face.panel.contentView as? OrbButton)
        let presenter = model.replies.presenter
        func items() throws -> [NSMenuItem] { try XCTUnwrap(button.contextMenu?()).items }

        XCTAssertEqual(try items().map { $0.title }, ["Settings…", "Hide Babybear", "Bear"])
        presenter.notice("Not sent.")
        XCTAssertEqual(try items().count, 3, "a notice is not a reply")
        presenter.set("Hello.", chunk: 0, turn: "a"); presenter.finish(); presenter.clear()
        let item = try XCTUnwrap(try items().first)
        XCTAssertEqual(item.title, "Show last reply")
        XCTAssertEqual(item.identifier?.rawValue, "face.menu.last_reply")
        _ = item.target?.perform(item.action, with: item)
        XCTAssertEqual(presenter.visibleText, "Hello.")
    }
}

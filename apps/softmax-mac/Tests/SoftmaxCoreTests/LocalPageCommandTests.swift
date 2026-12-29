import XCTest
@testable import SoftmaxCore

final class LocalPageCommandTests: XCTestCase {
    func testWholeRequestsOnly() {
        for (text, expected) in [("dark mode", LocalPageCommand.dark),
                                 (" Turn on dark mode. ", .dark),
                                 ("turn off dark mode", .normal),
                                 ("undo the last change", .undo),
                                 ("larger text", .larger), ("smaller text", .smaller)] {
            XCTAssertEqual(LocalPageCommand.parse(text), expected)
        }
        for text in ["make only the sidebar dark", "dark mode except images", "dark mode always",
                     "dark mode and send it", "undo", "undo the last email", "remove ads",
                     "delete the last change", "archive", "buy", "dark mode\n", "dark mode!",
                     "make this site dark every time", "if it is bright, dark mode", "dаrk mode"] {
            XCTAssertNil(LocalPageCommand.parse(text), text)
        }
    }

    func testPresetsCannotCommitOrPersist() {
        for command in LocalPageCommand.allCases {
            XCTAssertTrue(["look", "css", "undo"].contains(command.edit["kind"] as? String ?? ""))
            XCTAssertNil(command.edit["ref"])
            XCTAssertNil(command.edit["script"])
        }
        XCTAssertEqual(LocalPageCommand.undo.edit["steps"] as? Int, 1)
        XCTAssertEqual(LocalPageCommand.normal.edit["look"] as? String, "normal")
    }
}

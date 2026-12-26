import XCTest
@testable import Softmax

@MainActor
final class ComposerDraftLengthTests: XCTestCase {
    func testLimitIs4096Bytes() {
        XCTAssertFalse(BabybearComposerView.isTooLong(""))
        XCTAssertFalse(BabybearComposerView.isTooLong(String(repeating: "x", count: 4096)))
        XCTAssertTrue(BabybearComposerView.isTooLong(String(repeating: "x", count: 4097)))
    }

    func testLimitCountsUTF8BytesNotCharacters() {
        // "é" is two bytes and "🐻" is four.
        XCTAssertFalse(BabybearComposerView.isTooLong(String(repeating: "é", count: 2048)))
        XCTAssertTrue(BabybearComposerView.isTooLong(String(repeating: "é", count: 2048) + "x"))
        XCTAssertFalse(BabybearComposerView.isTooLong(String(repeating: "🐻", count: 1024)))
        XCTAssertTrue(BabybearComposerView.isTooLong(String(repeating: "🐻", count: 1024) + "x"))
    }

    func testSurroundingWhitespaceDoesNotCount() {
        let fits = String(repeating: "x", count: 4096)
        XCTAssertFalse(BabybearComposerView.isTooLong(" \n\t" + fits + "\n\n "))
        XCTAssertTrue(BabybearComposerView.isTooLong(fits + " x"))
    }
}

import XCTest
@testable import SoftmaxCore

final class ListedWindowsTests: XCTestCase {
    func testAnIdStaysWithItsWindowWhenAnEarlierOneCloses() {
        var listed = ListedWindows<Int>()
        let first = listed.list([10, 20])
        XCTAssertEqual(first.map { listed.window($0) }, [10, 20])
        XCTAssertTrue(first.allSatisfy { $0.utf8.count <= 32 })
        XCTAssertEqual(listed.list([20, 30]).first, first[1])
        XCTAssertNil(listed.window(first[0]), "a closed window's id names nothing")
        XCTAssertFalse(listed.list([10]).contains(first[0]), "an id is never used again")
    }
}

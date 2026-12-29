import AppKit
import XCTest
@testable import SoftmaxCore
@testable import Softmax

@MainActor
final class ClipboardWriteTests: XCTestCase {
    func testAValidCallReplacesAPrivatePasteboardAndARefusedOneLeavesIt() throws {
        let pasteboard = NSPasteboard.withUniqueName()
        defer { pasteboard.releaseGlobally() }
        pasteboard.clearContents()
        XCTAssertTrue(pasteboard.setString("before", forType: .string))
        let core = ClipboardCore(controller: PasteboardClipboard(pasteboard: pasteboard))
        let change = pasteboard.changeCount

        XCTAssertThrowsError(try core.write(["text": String(repeating: "a", count: 8193)]))
        XCTAssertThrowsError(try core.write(["text": "after", "extra": "x"]))
        XCTAssertEqual(pasteboard.changeCount, change)
        XCTAssertEqual(pasteboard.string(forType: .string), "before")

        let result = try core.write(["text": "after"])
        XCTAssertEqual(result["copied"] as? Bool, true)
        XCTAssertEqual(pasteboard.string(forType: .string), "after")
    }
}

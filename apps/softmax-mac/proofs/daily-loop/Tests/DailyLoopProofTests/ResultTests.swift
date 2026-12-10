import XCTest
import CogletTypes
@testable import DailyLoopProof

final class ResultTests: XCTestCase {
    func result(_ status: String = "succeeded", _ valueStatus: String = "succeeded", _ summary: CBORValue = .text("marker")) -> CBORValue {
        .record([("status", .text(status)), ("value", .record([("status", .text(valueStatus)), ("summary", summary)]))])
    }
    func testActualSummaryRequiredNotDebugRendering() {
        XCTAssertTrue(resultMatches(result(), expected: "marker"))
        XCTAssertFalse(resultMatches(result("failed"), expected: "marker"))
        XCTAssertFalse(resultMatches(result("succeeded", "failed"), expected: "marker"))
        XCTAssertFalse(resultMatches(result("succeeded", "succeeded", .unsigned(1)), expected: nil))
        XCTAssertFalse(resultMatches(.record([("status", .text("succeeded")), ("marker", .text("marker"))]), expected: "marker"))
        XCTAssertFalse(resultMatches(result(), expected: "absent"))
    }
    func testNativeOwnersRemainUnavailable() async {
        let owner = UnavailableOwner("screen.")
        XCTAssertTrue(owner.actionOperations.isEmpty)
        XCTAssertTrue(owner.readOperations.isEmpty)
        XCTAssertTrue(owner.eventOperations.isEmpty)
        do {
            _ = try await owner.performAction(operation: "screen.capture", args: .record([]), owner: "fixture", actionID: "fixture")
            XCTFail("must refuse native capture")
        } catch { }
    }
}

import Foundation
import XCTest
import CogletTypes
@testable import SoftmaxRuntime

final class RuntimeSpeechWorkBindingTests: XCTestCase {
    private func action(turn: String = "turn", workEpoch: UInt64 = 7) -> RuntimeAction {
        RuntimeAction(action: .record([
            ("id", .text(String(repeating: "1", count: 32))),
            ("coglet", .text("coglet:" + String(repeating: "a", count: 64))),
            ("capability", .text("speech.work_result")),
            ("args", .record([("turn", .text(turn)), ("call", .text(String(repeating: "2", count: 32))),
                               ("epoch", .unsigned(workEpoch)), ("status", .text("succeeded")),
                               ("value", .record([("summary", .text("verified"))]))])),
            ("deadline", .unsigned(1000))]), epoch: 1)
    }
    func testProviderBindingRequiresExactWorkEpochAndTurn() {
        var request = action()
        XCTAssertNil(request.speechProviderGeneration)
        request.bindSpeechProvider(["old": (epoch: 6, turn: .text("turn"))])
        XCTAssertNil(request.speechProviderGeneration)
        request.bindSpeechProvider(["wrong-turn": (epoch: 7, turn: .text("other"))])
        XCTAssertNil(request.speechProviderGeneration)
        request.bindSpeechProvider(["captured": (epoch: 7, turn: .text("turn"))])
        XCTAssertEqual(request.speechProviderGeneration, "captured")
        // A successor cannot acquire return authority just by reusing the call.
        request.bindSpeechProvider(["successor": (epoch: 8, turn: .text("turn"))])
        XCTAssertNil(request.speechProviderGeneration)
    }
    func testAmbiguousOrRetiredProviderBindingFailsClosed() {
        var request = action()
        request.bindSpeechProvider(["one": (epoch: 7, turn: .text("turn")), "two": (epoch: 7, turn: .text("turn"))])
        XCTAssertNil(request.speechProviderGeneration)
        request.bindSpeechProvider([:])
        XCTAssertNil(request.speechProviderGeneration)
    }
}

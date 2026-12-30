import AppKit
import XCTest
@testable import SoftmaxOverlay

@MainActor
final class OverlayEscapeKeyMonitorTests: XCTestCase {
    private func key(_ code: UInt16) throws -> NSEvent {
        try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [],
            timestamp: 0, windowNumber: 0, context: nil, characters: "", charactersIgnoringModifiers: "",
            isARepeat: false, keyCode: code))
    }

    func testAllSubscribersRunBeforeLocalEscapeIsConsumedEvenWhenTheyStop() throws {
        let dispatcher = OverlayEscapeDispatcher()
        let first = AppKitOverlayEscapeKeyMonitor(dispatcher: dispatcher)
        let second = AppKitOverlayEscapeKeyMonitor(dispatcher: dispatcher)
        defer { first.stop(); second.stop() }
        var called: Set<String> = []
        first.start { called.insert("first"); first.stop(); return true }
        second.start { called.insert("second"); second.stop(); return true }
        let escape = try key(53)
        let other = try key(0)
        XCTAssertTrue(dispatcher.handleLocalEvent(other) === other)
        XCTAssertTrue(called.isEmpty)
        XCTAssertNil(dispatcher.handleLocalEvent(escape))
        XCTAssertEqual(called, ["first", "second"])
        XCTAssertTrue(dispatcher.handleLocalEvent(escape) === escape)
    }

    func testFalseResultDoesNotPreventOtherSubscribersAndStartReplacesCallback() throws {
        let dispatcher = OverlayEscapeDispatcher()
        let first = AppKitOverlayEscapeKeyMonitor(dispatcher: dispatcher)
        let second = AppKitOverlayEscapeKeyMonitor(dispatcher: dispatcher)
        defer { first.stop(); second.stop() }
        var calls = 0
        first.start { XCTFail("replaced callback"); return true }
        first.start { calls += 1; return false }
        second.start { calls += 1; return true }
        let escape = try key(53)
        XCTAssertNil(dispatcher.handleLocalEvent(escape))
        XCTAssertEqual(calls, 2)
        second.stop()
        XCTAssertTrue(dispatcher.handleLocalEvent(escape) === escape)
        XCTAssertEqual(calls, 3)
    }
}

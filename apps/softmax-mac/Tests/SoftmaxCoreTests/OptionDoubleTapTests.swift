import XCTest
@testable import SoftmaxCore

final class OptionDoubleTapTests: XCTestCase {
    func testBothSidesAndInclusiveGap() {
        for code in [58, 61] {
            var tap = OptionDoubleTap()
            XCTAssertEqual(tap.receive(code: code, down: true, clean: true, at: 0), .none)
            XCTAssertTrue(tap.provisional(at: 0.249))
            XCTAssertEqual(tap.receive(code: code, down: false, clean: true, at: 0.125), .none)
            XCTAssertEqual(tap.receive(code: code, down: true, clean: true, at: 0.475), .secondPress)
            XCTAssertEqual(tap.receive(code: code, down: false, clean: true, at: 0.5), .hide)
            XCTAssertFalse(tap.provisional(at: 0.5))
        }
    }
    func testLimitsAndInterruptions() {
        for duration in [0.250, 0.251, 1] {
            var tap = OptionDoubleTap()
            _ = tap.receive(code: 61, down: true, clean: true, at: 0)
            _ = tap.receive(code: 61, down: false, clean: true, at: duration)
            XCTAssertEqual(tap.receive(code: 61, down: true, clean: true, at: duration + 0.1), .none)
        }
        for kind in 0..<4 {
            var tap = OptionDoubleTap()
            _ = tap.receive(code: 61, down: true, clean: true, at: 0)
            _ = tap.receive(code: 61, down: false, clean: true, at: 0.1)
            switch kind {
            case 0: _ = tap.interrupt() // mouse/key input
            case 1: _ = tap.receive(code: 58, down: true, clean: true, at: 0.2)
            case 2: _ = tap.receive(code: 61, down: true, clean: false, at: 0.2)
            default: _ = tap.expire(at: 0.451)
            }
            XCTAssertNotEqual(tap.receive(code: 61, down: true, clean: true, at: 0.5), .secondPress)
        }
    }
    func testSecondHoldResumesInsteadOfHiding() {
        var tap = OptionDoubleTap()
        _ = tap.receive(code: 58, down: true, clean: true, at: 0)
        _ = tap.receive(code: 58, down: false, clean: true, at: 0.1)
        XCTAssertEqual(tap.receive(code: 58, down: true, clean: true, at: 0.2), .secondPress)
        XCTAssertEqual(tap.expire(at: 0.449), .none)
        XCTAssertEqual(tap.expire(at: 0.451), .resume)
        XCTAssertEqual(tap.receive(code: 58, down: false, clean: true, at: 0.6), .none)
    }
}

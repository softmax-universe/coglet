import XCTest
@testable import BearKit

final class AdaptiveRenderScaleTests: XCTestCase {
    private func feed(_ scale: inout AdaptiveRenderScale, _ seconds: Double, count: Int = 20) {
        for _ in 0..<count { scale.record(gpuSeconds: seconds) }
    }

    func testSlowFramesLowerScaleAndFastFramesRestoreNative() {
        var scale = AdaptiveRenderScale()
        feed(&scale, 0.003)
        XCTAssertEqual(scale.scale, 0.9, accuracy: 0.000001)
        feed(&scale, 0.0004, count: 40)
        XCTAssertEqual(scale.scale, 1)
    }

    func testSingleSpikeDoesNotChangeScale() {
        var scale = AdaptiveRenderScale()
        feed(&scale, 0.001, count: 19)
        scale.record(gpuSeconds: 0.1)
        XCTAssertEqual(scale.scale, 1)
        feed(&scale, 0.001)
        XCTAssertEqual(scale.scale, 1)
    }

    func testBoundsHoldUnderSustainedLoadAndRecovery() {
        var scale = AdaptiveRenderScale()
        for _ in 0..<100 {
            feed(&scale, 0.01)
            XCTAssertGreaterThanOrEqual(scale.scale, AdaptiveRenderScale.minimumScale)
            XCTAssertLessThanOrEqual(scale.scale, 1)
        }
        XCTAssertEqual(scale.scale, AdaptiveRenderScale.minimumScale)
        feed(&scale, 0.0001, count: 2000)
        XCTAssertEqual(scale.scale, 1)
    }

    func testMissingAndInvalidTimingsDoNotAdvanceWindow() {
        var scale = AdaptiveRenderScale()
        feed(&scale, 0.003, count: 19)
        for value: Double? in [nil, .nan, .infinity, -.infinity, 0, -1] {
            scale.record(gpuSeconds: value)
            XCTAssertEqual(scale.scale, 1)
        }
        scale.record(gpuSeconds: 0.003)
        XCTAssertEqual(scale.scale, 0.9, accuracy: 0.000001)
    }

    func testDeadBandKeepsReducedScaleAndRequiresFullWindow() {
        var scale = AdaptiveRenderScale()
        feed(&scale, 0.003, count: 19)
        XCTAssertEqual(scale.scale, 1)
        scale.record(gpuSeconds: 0.003)
        let reduced = scale.scale
        feed(&scale, 0.001, count: 200)
        XCTAssertEqual(scale.scale, reduced)
        feed(&scale, 0.0004, count: 19)
        XCTAssertEqual(scale.scale, reduced)
        scale.record(gpuSeconds: 0.0004)
        XCTAssertGreaterThan(scale.scale, reduced)
    }
}

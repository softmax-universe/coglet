import XCTest
import SoftmaxCore
import BabybearFace
@testable import Softmax

@MainActor
final class BabybearGestureTests: XCTestCase {
    func testRepeatedGestureRestartsThroughPresentationWithoutRestartingOnRedraw() throws {
        var now = 0.0
        let driver = LocalFaceDriver(now: { now })
        let player = BearFacePlayer()
        driver.setState(.speaking(level: 0.8))
        try driver.setExpression("happy", intensity: 1000, durationMS: 10000)

        // Use the same projection and FloatingBear inputs as BabybearPresence,
        // then the same player entry point used by BearFaceView (not beat()).
        func frame() -> BearPose {
            let bear = BabybearPresentation(driver: driver).floatingBear()
            return player.frame(bear.expression, now: now, level: bear.mouth,
                                animationSequence: bear.animationSequence)
        }
        _ = frame()
        now = 0.1
        try driver.setExpression("yes", intensity: 1000, durationMS: 5000)
        let firstSequence = driver.animationSequence
        _ = frame()
        now = 0.7
        XCTAssertEqual(frame().time, 0.6, accuracy: 0.0001)
        try driver.setExpression("yes", intensity: 1000, durationMS: 5000)
        XCTAssertNotEqual(driver.animationSequence, firstSequence)
        _ = frame()
        now = 1.0 // after cross-fade, before either gesture's deadline
        let restarted = frame()
        XCTAssertEqual(restarted.time, 0.3, accuracy: 0.0001)
        XCTAssertGreaterThan(restarted.mo, 0)
        now = 1.1
        XCTAssertEqual(frame().time, 0.4, accuracy: 0.0001, "Redraw must not restart the gesture")
        now = 1.91 // second yes expires at 1.9, not the first yes's 1.3
        _ = frame()
        XCTAssertEqual(player.showing, "happy")
        XCTAssertEqual(driver.state, .speaking(level: 0.8))
        XCTAssertEqual(driver.animationSequence, firstSequence + 1)
    }

    func testImmediateResetCancelsRetriggeredGesture() throws {
        let driver = LocalFaceDriver()
        let player = BearFacePlayer()
        try driver.setExpression("yes", intensity: 1000, durationMS: 5000)
        var bear = BabybearPresentation(driver: driver).floatingBear()
        _ = player.frame(bear.expression, now: 0, level: bear.mouth,
                         animationSequence: bear.animationSequence)
        try driver.setExpression("neutral", intensity: 0, durationMS: 0)
        bear = BabybearPresentation(driver: driver).floatingBear()
        _ = player.frame(bear.expression, now: 0.1, level: bear.mouth,
                         animationSequence: bear.animationSequence)
        XCTAssertEqual(player.showing, "idle")
    }
}

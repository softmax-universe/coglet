import XCTest
@testable import BabybearFace

final class BearVoicePoseTests: XCTestCase {
    func testMouthShapesAndPause() {
        let round = BearVoicePose(shape: "round", level: 0.5, speaking: true).apply(to: BearPose())
        let wide = BearVoicePose(shape: "wide", level: 0.5, speaking: true).apply(to: BearPose())
        XCTAssertLessThan(round.mw, wide.mw)
        XCTAssertGreaterThan(round.mo, wide.mo)
        var talking = BearPose(); talking.mo = 0.8; talking.talk = 1
        let pause = BearVoicePose(speaking: true).apply(to: talking)
        XCTAssertEqual(pause.mo, 0); XCTAssertEqual(pause.talk, 0)
    }
    func testAccentListeningAndReduceMotion() {
        let base = BearPose()
        let accent = BearVoicePose(emphasis: 1).apply(to: base)
        XCTAssertGreaterThan(accent.hy, base.hy)
        XCTAssertLessThan(accent.browY, base.browY)
        let listen = BearVoicePose(listening: 0.7).apply(to: base)
        XCTAssertNotEqual(listen.earL, base.earL)
        XCTAssertEqual(listen.mo, 0)
        let calm = BearVoicePose(emphasis: 1, listening: 1, calm: true).apply(to: base)
        XCTAssertEqual(calm.hy, base.hy); XCTAssertEqual(calm.rot, base.rot)
        XCTAssertEqual(calm.browY, base.browY); XCTAssertEqual(calm.earL, base.earL)
    }
}

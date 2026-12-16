import XCTest
@testable import BabybearFace

final class BabybearFaceTests: XCTestCase {
    func testBundledRigHasAnimatedStatesAndReactions() {
        let library = BearLibrary.shared
        for name in ["idle", "listening", "thinking", "speaking", "happy"] {
            XCTAssertEqual(library.resolve(name).name, name)
            XCTAssertTrue(BearFaceRig.pose(library.resolve(name), 0.5, 0.6).isFinite)
        }
        XCTAssertFalse(library.beats.isEmpty)
    }

    func testAudioDrivesMouthWithoutProceduralSpeech() {
        let speaking = BearLibrary.shared.resolve("speaking")
        let quiet = BearFaceRig.pose(speaking, 0.5, 0)
        let loud = BearFaceRig.pose(speaking, 0.5, 1)
        XCTAssertGreaterThan(loud.mo, quiet.mo)
        XCTAssertEqual(ClayUniforms(loud).v.count, 10)
    }

    func testAudioMouthSurvivesMoodAndReactionOverlays() {
        for name in ["happy", "sad", "poke", "idle"] {
            let expression = BearLibrary.shared.resolve(name)
            let quiet = BearFaceRig.pose(expression, 0.5, 0)
            let loud = BearFaceRig.pose(expression, 0.5, 1)
            XCTAssertGreaterThan(loud.mo, quiet.mo, name)
            for intensity in [0.0, 0.5, 1.0] {
                let composed = BearFacePresentation.strength(loud, intensity: intensity,
                    library: .shared, time: 0.5, mouthLevel: 1)
                XCTAssertEqual(composed.mo, loud.mo, "\(name) at \(intensity)")
            }
        }
    }

    func testHiddenFaceAndReduceMotionPolicy() {
        XCTAssertFalse(BearFaceView.isVisible(shown: true, scenePhase: .active, luminanceReduced: false, sceneVisibleOverride: false))
        XCTAssertTrue(BearFaceView.isVisible(shown: true, scenePhase: .background, luminanceReduced: false, sceneVisibleOverride: true))
        XCTAssertFalse(BearFaceView.anticsEnabled(visible: true, reduceMotion: true))
    }

    func testClayRendersTransparentPixelsAndDistinctMouthFrames() throws {
        let renderer = try ClayRenderer()
        let expression = BearLibrary.shared.resolve("speaking")
        let quiet = try XCTUnwrap(renderer.image(ClayUniforms(BearFaceRig.pose(expression, 0.5, 0)), pixels: 96))
        let loud = try XCTUnwrap(renderer.image(ClayUniforms(BearFaceRig.pose(expression, 0.5, 1)), pixels: 96))
        let a = try XCTUnwrap(quiet.dataProvider?.data) as Data
        let b = try XCTUnwrap(loud.dataProvider?.data) as Data
        XCTAssertNotEqual(a, b)
        XCTAssertTrue(stride(from: 3, to: a.count, by: 4).contains { a[$0] == 0 })
        XCTAssertTrue(stride(from: 3, to: a.count, by: 4).contains { a[$0] > 0 })
    }
}

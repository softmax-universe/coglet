import Sparkle
import XCTest
@testable import SoftmaxApp

final class UpdateDefersDuringAudioTests: XCTestCase {
    @MainActor
    func testSparkleInstallationAndRelaunchCallbacksAreExported() {
        let delegate = UpdateAvailability()
        XCTAssertTrue(delegate.responds(
            to: #selector(SPUUpdaterDelegate.updater(_:willInstallUpdateOnQuit:immediateInstallationBlock:))))
        XCTAssertTrue(delegate.responds(
            to: #selector(SPUUpdaterDelegate.updater(_:shouldPostponeRelaunchForUpdate:untilInvokingBlock:))))
        XCTAssertTrue(delegate.responds(
            to: #selector(SPUUpdaterDelegate.updater(_:willInstallUpdate:))))
    }

    @MainActor
    func testWaitsForBothCaptureAndPlaybackThenResumesExactlyOnce() {
        final class Audio {
            var capture = true
            var playback = false
            var resumed = 0
        }
        let audio = Audio()
        let gate = UpdateAudioDeferral()
        gate.audioIsActive = { audio.capture || audio.playback }
        XCTAssertTrue(gate.postponeIfActive { audio.resumed += 1 })
        XCTAssertFalse(gate.resumeIfIdle())

        // Capture ended as native playback began. An idle notification from
        // either device alone cannot release the installation.
        audio.capture = false
        audio.playback = true
        XCTAssertTrue(gate.postponeIfActive { XCTFail("duplicate continuation called") })
        XCTAssertFalse(gate.resumeIfIdle())
        XCTAssertEqual(audio.resumed, 0)

        audio.playback = false
        XCTAssertTrue(gate.resumeIfIdle())
        XCTAssertFalse(gate.resumeIfIdle())
        XCTAssertFalse(gate.postponeIfActive { XCTFail("idle path owns no continuation") })
        XCTAssertEqual(audio.resumed, 1)
    }

    @MainActor
    func testAbortedCycleDropsContinuationAndNextCycleCanResume() {
        final class Audio { var active = true; var resumed = false }
        let audio = Audio()
        let gate = UpdateAudioDeferral()
        gate.audioIsActive = { audio.active }
        XCTAssertTrue(gate.postponeIfActive { XCTFail("aborted installation resumed") })
        gate.reset()
        XCTAssertTrue(gate.postponeIfActive { audio.resumed = true })
        audio.active = false
        XCTAssertTrue(gate.resumeIfIdle())
        XCTAssertTrue(audio.resumed)
    }

    @MainActor
    func testResumesAutomaticallyAfterNativeAudioDrains() async throws {
        final class Audio { var active = true; var resumed = false }
        let audio = Audio()
        let gate = UpdateAudioDeferral()
        gate.audioIsActive = { audio.active }
        XCTAssertTrue(gate.postponeIfActive { audio.resumed = true })
        audio.active = false
        let deadline = ContinuousClock.now + .seconds(2)
        while !audio.resumed && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertTrue(audio.resumed)
    }
}

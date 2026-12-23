import Sparkle
import XCTest
@testable import Softmax

final class UpdateDefersDuringAudioTests: XCTestCase {
    @MainActor
    func testSparkleInstallationAndRelaunchCallbacksPostponeUntilAudioStops() {
        final class Audio {
            var active = true
            var resumed = 0
        }
        let audio = Audio()
        let delegate = UpdateAvailability()
        let sparkleDelegate: any SPUUpdaterDelegate = delegate
        let controller = SPUStandardUpdaterController(
            startingUpdater: false, updaterDelegate: sparkleDelegate, userDriverDelegate: nil)
        let updater = controller.updater
        let update = SUAppcastItem.empty()
        delegate.installation.audioIsActive = { audio.active }

        delegate.automaticInstallation.audioIsActive = { audio.active }
        XCTAssertEqual(sparkleDelegate.updater?(updater, willInstallUpdateOnQuit: update,
            immediateInstallationBlock: { audio.resumed += 1 }), true)
        XCTAssertEqual(audio.resumed, 0)
        audio.active = false
        XCTAssertTrue(delegate.automaticInstallation.resumeIfIdle())

        audio.active = true
        XCTAssertEqual(sparkleDelegate.updater?(updater, shouldPostponeRelaunchForUpdate: update,
            untilInvokingBlock: { audio.resumed += 1 }), true)
        XCTAssertEqual(audio.resumed, 1)
        audio.active = false
        XCTAssertTrue(delegate.installation.resumeIfIdle())
        XCTAssertEqual(audio.resumed, 2)

        sparkleDelegate.updater?(updater, willInstallUpdate: update)
        XCTAssertNotNil(delegate.installationToken)
        sparkleDelegate.updater?(updater, didFinishUpdateCycleFor: .updates, error: nil)
        XCTAssertNil(delegate.installationToken)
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

    @MainActor
    func testAutomaticUpdateRelaunchesOnlyAfterAnUninterruptedQuietPeriod() async throws {
        final class Use { var active = false; var resumed = false }
        let use = Use()
        let gate = UpdateAudioDeferral()
        gate.audioIsActive = { use.active }
        let quiet = Duration.seconds(1)
        gate.postponeUntilQuiet(for: quiet, poll: .milliseconds(10)) { use.resumed = true }
        // Part of the quiet period passes, then new activity must restart all of it.
        try await Task.sleep(for: .milliseconds(300))
        use.active = true
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertFalse(use.resumed)
        use.active = false
        let stopped = ContinuousClock.now
        while !use.resumed && ContinuousClock.now < stopped + .seconds(10) {
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertTrue(use.resumed)
        XCTAssertGreaterThan(ContinuousClock.now - stopped, quiet - .milliseconds(50))
        XCTAssertFalse(gate.resumeIfIdle(), "the handoff runs once")
    }

    @MainActor
    func testFinishedCycleDropsAWaitingAutomaticInstallation() {
        let delegate = UpdateAvailability()
        let sparkleDelegate: any SPUUpdaterDelegate = delegate
        let updater = SPUStandardUpdaterController(
            startingUpdater: false, updaterDelegate: sparkleDelegate, userDriverDelegate: nil).updater
        XCTAssertEqual(sparkleDelegate.updater?(updater, willInstallUpdateOnQuit: SUAppcastItem.empty(),
            immediateInstallationBlock: { XCTFail("dropped installation resumed") }), true)
        sparkleDelegate.updater?(updater, didFinishUpdateCycleFor: .updatesInBackground, error: nil)
        XCTAssertFalse(delegate.automaticInstallation.resumeIfIdle())
    }

    @MainActor
    func testTurnStartedAfterQuietHoldsOnlyAnAutomaticInstall() {
        final class Use { var turn = false; var installs = 0 }
        let use = Use()
        let delegate = UpdateAvailability()
        let sparkleDelegate: any SPUUpdaterDelegate = delegate
        let updater = SPUStandardUpdaterController(
            startingUpdater: false, updaterDelegate: sparkleDelegate, userDriverDelegate: nil).updater
        let update = SUAppcastItem.empty()
        delegate.holdInstallation(audio: { false }, turn: { use.turn })
        let handOff = { sparkleDelegate.updater?(updater, willInstallUpdateOnQuit: update,
            immediateInstallationBlock: {}) }
        let postpone = { sparkleDelegate.updater?(updater, shouldPostponeRelaunchForUpdate: update,
            untilInvokingBlock: { use.installs += 1 }) }

        XCTAssertEqual(handOff(), true)
        XCTAssertTrue(delegate.automaticInstallation.resumeIfIdle())
        use.turn = true
        XCTAssertEqual(postpone(), true)
        XCTAssertFalse(delegate.installation.resumeIfIdle())
        use.turn = false
        XCTAssertTrue(delegate.installation.resumeIfIdle())
        XCTAssertEqual(use.installs, 1)

        sparkleDelegate.updater?(updater, didFinishUpdateCycleFor: .updates, error: nil)
        XCTAssertFalse(delegate.installsAutomatically)
        XCTAssertEqual(handOff(), true)
        use.turn = true
        XCTAssertTrue(delegate.installWaitingUpdate())
        XCTAssertEqual(postpone(), false, "the person asked for this install")
    }

    @MainActor
    func testExplicitRequestInstallsAWaitingUpdateWhileInUse() {
        var installs = 0
        let gate = UpdateAudioDeferral()
        gate.audioIsActive = { true }
        XCTAssertFalse(gate.resumeNow())
        gate.postponeUntilQuiet(for: .seconds(60)) { installs += 1 }
        XCTAssertTrue(gate.isWaiting)
        XCTAssertFalse(gate.resumeIfIdle())
        XCTAssertTrue(gate.resumeNow())
        XCTAssertFalse(gate.resumeNow())
        XCTAssertEqual(installs, 1)
    }
}

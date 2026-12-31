import AVFoundation
import SoftmaxCore
import XCTest
@testable import Softmax

@MainActor final class AudioPlaybackPreparationTests: XCTestCase {
    // Two seconds of silent PCM; no external audio or output device fixture required to prepare.
    private var wave: Data {
        func le(_ value: Int, _ count: Int) -> [UInt8] {
            (0..<count).map { UInt8((value >> ($0 * 8)) & 255) }
        }
        var data = Data("RIFF".utf8)
        data.append(contentsOf: le(32_036, 4) + Array("WAVEfmt ".utf8))
        data.append(contentsOf: le(16, 4) + le(1, 2) + le(1, 2) + le(8000, 4)
            + le(16_000, 4) + le(2, 2) + le(16, 2))
        data.append(contentsOf: Array("data".utf8) + le(32_000, 4))
        data.append(Data(repeating: 0, count: 32_000))
        return data
    }

    private actor HeldPreparation {
        private var continuation: CheckedContinuation<Void, Never>?
        private var waiter: CheckedContinuation<Void, Never>?
        private(set) var cancelled = false
        private(set) var onMainThread = true
        private weak var prepared: PreparedAudioPlayback?

        // Hold a genuinely prepared player and deliberately return it even after cancellation.
        private func makePreparedPlayer(_ data: Data) throws -> PreparedAudioPlayback {
            // Observe the synchronous AVFoundation work itself, before the held async phase.
            // Thread.isMainThread is unavailable directly in an async context on Darwin.
            onMainThread = Thread.isMainThread
            return try PreparedAudioPlayback(data: data)
        }

        func prepare(_ data: Data) async throws -> PreparedAudioPlayback {
            let result = try makePreparedPlayer(data)
            prepared = result
            await withCheckedContinuation {
                continuation = $0
                waiter?.resume(); waiter = nil
            }
            cancelled = Task.isCancelled
            return result
        }
        func started() async {
            if continuation == nil { await withCheckedContinuation { waiter = $0 } }
        }
        func resume() { continuation?.resume(); continuation = nil }
        var releasedPreparedPlayer: Bool { prepared == nil }
    }

    private func session(prepare: @escaping AudioSurfaceSession.PreparePlayback) -> AudioSurfaceSession {
        let data = wave
        return AudioSurfaceSession(audio: DisplayAudio(url: URL(string: "https://example.com/a.wav")!),
            policy: .standard(), load: { _, _ in data }, decodeWaveform: { _, _ in [] },
            preparePlayback: prepare)
    }

    func testHeldPreparationAllowsHeartbeatAndCloseAndReleasesLatePlayer() async {
        let gate = HeldPreparation()
        let session = session { try await gate.prepare($0, enteredOnMainThread: Thread.isMainThread) }
        let loading = session.loading
        await gate.started()
        // This hop must finish while preparation is still held, not after it resumes.
        let heartbeat = await Task { @MainActor in true }.value
        XCTAssertTrue(heartbeat)
        let onMainThread = await gate.onMainThread
        XCTAssertFalse(onMainThread)
        XCTAssertEqual(session.phase, .loading)
        XCTAssertNil(session.player)
        session.togglePlay()
        XCTAssertFalse(session.playing)
        session.stopAndRelease()
        XCTAssertNil(session.loading)
        await gate.resume()
        await loading?.value
        let cancelled = await gate.cancelled
        let released = await gate.releasedPreparedPlayer
        XCTAssertTrue(cancelled)
        XCTAssertTrue(released, "A late handoff must not retain its prepared player")
        XCTAssertNil(session.player)
        XCTAssertNotEqual(session.phase, .ready)
        XCTAssertEqual(session.duration, 0)
        session.togglePlay(); session.retry()
        XCTAssertFalse(session.playing)
        XCTAssertNil(session.loading)
    }

    func testHeldPreparationAppliesPendingSeekAndLatestRateOnlyWhenReady() async throws {
        let gate = HeldPreparation()
        let session = session { try await gate.prepare($0, enteredOnMainThread: Thread.isMainThread) }
        defer { session.stopAndRelease() }
        await gate.started()
        session.setRate(1.5)
        XCTAssertTrue(session.seek(to: 0.75, span: 0))
        XCTAssertNil(session.player)
        await gate.resume()
        await session.loading?.value
        XCTAssertEqual(session.phase, .ready)
        let player = try XCTUnwrap(session.player)
        XCTAssertEqual(player.rate, 1.5)
        XCTAssertEqual(player.currentTime, 0.75, accuracy: 0.05)
        XCTAssertEqual(session.pinnedSpan, 0)
        session.togglePlay()
        XCTAssertTrue(session.playing)
        XCTAssertTrue(player.isPlaying)
        session.togglePlay()
        XCTAssertFalse(session.playing)
        XCTAssertTrue(session.seek(to: 1))
        XCTAssertEqual(player.currentTime, 1, accuracy: 0.05)
    }

    private actor FailOnce {
        enum Failure: Error { case unavailable }
        private var attempts = 0
        func prepare(_ data: Data) throws -> PreparedAudioPlayback {
            attempts += 1
            if attempts == 1 { throw Failure.unavailable }
            return try PreparedAudioPlayback(data: data)
        }
    }

    func testPreparationFailureCanRetryWithPendingSeekAndRate() async {
        let attempts = FailOnce()
        let session = session { try await attempts.prepare($0) }
        defer { session.stopAndRelease() }
        XCTAssertTrue(session.seek(to: 0.5))
        session.setRate(2)
        await session.loading?.value
        XCTAssertEqual(session.phase, .failed)
        XCTAssertNil(session.player)
        session.retry()
        await session.loading?.value
        XCTAssertEqual(session.phase, .ready)
        XCTAssertEqual(session.player?.rate, 2)
        XCTAssertEqual(session.time, 0.5, accuracy: 0.05)
    }

    func testDefaultPreparationRejectsInvalidData() async {
        let session = AudioSurfaceSession(audio: DisplayAudio(url: URL(string: "https://example.com/a.wav")!),
            policy: .standard(), load: { _, _ in Data("invalid".utf8) })
        defer { session.stopAndRelease() }
        await session.loading?.value
        XCTAssertEqual(session.phase, .failed)
        XCTAssertNil(session.player)
    }
}

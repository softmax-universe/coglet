import AppKit
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

@MainActor final class AudioSurfaceLayoutTests: XCTestCase {
    private let transcript = [DisplayAudio.Span(start: 0, end: 1, text: String(repeating: "Long sentence ", count: 20)),
                              DisplayAudio.Span(start: 1, end: 2, text: "Next")]

    /// Two seconds of 8 kHz mono 16-bit silence with one loud sample.
    private var wave: Data {
        func le(_ value: Int, _ bytes: Int) -> [UInt8] { (0..<bytes).map { UInt8((value >> ($0 * 8)) & 255) } }
        var samples = [UInt8](repeating: 0, count: 32_000)
        samples[1] = 0x40
        var data = Data("RIFF".utf8)
        data.append(contentsOf: le(36 + samples.count, 4))
        data.append(contentsOf: Array("WAVEfmt ".utf8))
        data.append(contentsOf: le(16, 4) + le(1, 2) + le(1, 2) + le(8000, 4) + le(16_000, 4) + le(2, 2) + le(16, 2))
        data.append(contentsOf: Array("data".utf8) + le(samples.count, 4))
        data.append(contentsOf: samples)
        return data
    }

    private func session(_ data: Data) -> AudioSurfaceSession {
        AudioSurfaceSession(audio: DisplayAudio(url: URL(string: "https://example.com/a.wav")!, transcript: transcript),
                            policy: .standard(), load: { _, _ in data })
    }

    func testSeekSpeedHighlightAndRelease() async throws {
        let session = session(wave)
        // Before the audio is there: applied once it is.
        XCTAssertTrue(session.seek(to: 1.5))
        await session.loading?.value
        await session.waveformLoading?.value
        XCTAssertEqual(session.phase, .ready)
        XCTAssertEqual(session.duration, 2, accuracy: 0.05)
        XCTAssertEqual(session.time, 1.5, accuracy: 0.05)
        XCTAssertEqual(session.peaks.count, AudioWaveform.buckets)
        XCTAssertEqual(session.peaks.max(), 1)
        XCTAssertEqual(session.activeSpan, 1)
        XCTAssertTrue(session.seek(to: 1.5, span: 0))
        XCTAssertEqual(session.activeSpan, 0)
        session.skip(-10)
        XCTAssertEqual(session.time, 0)
        session.skip(10)
        XCTAssertLessThan(session.time, 2)
        session.setRate(2); session.setRate(3)
        XCTAssertEqual(session.rate, 2)
        XCTAssertEqual(session.player?.rate, 2)
        session.stopAndRelease(); session.stopAndRelease()
        XCTAssertNil(session.player)
        XCTAssertTrue(session.peaks.isEmpty)
        XCTAssertFalse(session.seek(to: 0))
    }

    func testBadDataFailsAndRefusesSeek() async {
        let session = session(Data("not audio".utf8))
        await session.loading?.value
        XCTAssertEqual(session.phase, .failed)
        XCTAssertFalse(session.seek(to: 1))
    }

    func testRetryRefusesAPathThatNowLeavesTheAllowedFolders() async throws {
        let files = FileManager.default
        let root = files.temporaryDirectory.appendingPathComponent("audio-retry-\(UUID().uuidString)")
        let allowed = root.appendingPathComponent("allowed", isDirectory: true)
        try files.createDirectory(at: allowed, withIntermediateDirectories: true)
        defer { try? files.removeItem(at: root) }
        let outside = root.appendingPathComponent("outside.wav")
        try wave.write(to: outside)
        let file = allowed.appendingPathComponent("clip.wav")
        try Data("not audio".utf8).write(to: file)
        let session = AudioSurfaceSession(audio: DisplayAudio(url: file),
            policy: DisplayURLPolicy(allowedFolders: [allowed]))
        defer { session.stopAndRelease() }
        await session.loading?.value
        XCTAssertEqual(session.phase, .failed)
        let failedAttempt = session.loading
        try files.removeItem(at: file)
        try files.createSymbolicLink(at: file, withDestinationURL: outside)
        session.retry()
        XCTAssertEqual(session.phase, .failed)
        XCTAssertEqual(session.loading, failedAttempt, "Denied retry must not start a loader")
        await session.loading?.value
        XCTAssertNil(session.player)
        XCTAssertTrue(session.peaks.isEmpty)
    }

    private actor HeldLoad {
        private var continuation: CheckedContinuation<Data, Never>?
        private var waiting: CheckedContinuation<Void, Never>?
        func data() async -> Data {
            await withCheckedContinuation { continuation = $0; waiting?.resume(); waiting = nil }
        }
        func started() async {
            if continuation == nil { await withCheckedContinuation { waiting = $0 } }
        }
        func resume(_ data: Data) { continuation?.resume(returning: data); continuation = nil }
    }

    func testCloseFencesALoaderThatIgnoresCancellation() async throws {
        let gate = HeldLoad()
        let session = AudioSurfaceSession(audio: DisplayAudio(url: URL(string: "https://example.com/a.wav")!),
            policy: .standard(), load: { _, _ in await gate.data() })
        let loading = session.loading
        await gate.started()
        session.stopAndRelease()
        await gate.resume(wave)
        await loading?.value
        XCTAssertTrue(session.released)
        XCTAssertNil(session.player)
        XCTAssertTrue(session.peaks.isEmpty)
    }

    /// Intentionally ignores cancellation so the session must reject a late result itself.
    private actor HeldWaveform {
        enum Failure: Error { case unavailable }
        private var continuation: CheckedContinuation<[Float], Error>?
        private var waiting: CheckedContinuation<Void, Never>?
        private(set) var cancelled = false

        func decode() async throws -> [Float] {
            defer { cancelled = Task.isCancelled }
            return try await withCheckedThrowingContinuation {
                continuation = $0
                waiting?.resume(); waiting = nil
            }
        }
        func started() async {
            if continuation == nil { await withCheckedContinuation { waiting = $0 } }
        }
        func complete(_ result: Result<[Float], Error>) {
            continuation?.resume(with: result); continuation = nil
        }
    }

    private func heldSession(_ gate: HeldWaveform) -> AudioSurfaceSession {
        let data = wave
        return AudioSurfaceSession(audio: DisplayAudio(url: URL(string: "https://example.com/a.wav")!,
                                                       transcript: transcript),
            policy: .standard(), load: { _, _ in data }, decodeWaveform: { _, _ in try await gate.decode() })
    }

    func testHeldWaveformDoesNotDelayReadyOrTranscriptSeekingAndLaterPublishes() async {
        let gate = HeldWaveform()
        let session = heldSession(gate)
        defer { session.stopAndRelease() }
        XCTAssertTrue(session.seek(to: 0.5))
        await session.loading?.value
        await gate.started()
        XCTAssertEqual(session.phase, .ready)
        XCTAssertNotNil(session.player)
        XCTAssertEqual(session.duration, 2, accuracy: 0.05)
        XCTAssertEqual(session.time, 0.5, accuracy: 0.05)
        XCTAssertTrue(session.peaks.isEmpty)
        XCTAssertTrue(session.seek(to: 1.5, span: 1))
        XCTAssertEqual(session.player?.currentTime ?? -1, 1.5, accuracy: 0.05)
        XCTAssertEqual(session.activeSpan, 1)
        await gate.complete(.success([0.25, 1, 0.5]))
        await session.waveformLoading?.value
        XCTAssertEqual(session.peaks, [0.25, 1, 0.5])
        XCTAssertEqual(session.phase, .ready)
        XCTAssertEqual(session.time, 1.5, accuracy: 0.05)
    }

    func testWaveformFailureLeavesPlaybackReadyAndSeekable() async {
        let gate = HeldWaveform()
        let session = heldSession(gate)
        defer { session.stopAndRelease() }
        await session.loading?.value
        await gate.started()
        XCTAssertEqual(session.phase, .ready)
        await gate.complete(.failure(HeldWaveform.Failure.unavailable))
        await session.waveformLoading?.value
        XCTAssertEqual(session.phase, .ready)
        XCTAssertNotNil(session.player)
        XCTAssertTrue(session.peaks.isEmpty)
        XCTAssertTrue(session.seek(to: 1))
        XCTAssertEqual(session.player?.currentTime ?? -1, 1, accuracy: 0.05)
    }

    func testCloseCancelsHeldWaveformAndRejectsLatePeaks() async {
        let gate = HeldWaveform()
        let session = heldSession(gate)
        await session.loading?.value
        await gate.started()
        XCTAssertEqual(session.phase, .ready)
        let waveform = session.waveformLoading
        session.stopAndRelease()
        XCTAssertNil(session.waveformLoading)
        await gate.complete(.success([1]))
        await waveform?.value
        let cancelled = await gate.cancelled
        XCTAssertTrue(cancelled)
        XCTAssertTrue(session.released)
        XCTAssertNil(session.player)
        XCTAssertTrue(session.peaks.isEmpty)
        XCTAssertFalse(session.playing)
        XCTAssertFalse(session.seek(to: 1))
    }

    func testWindowCloseReleasesAudio() throws {
        let window = AppKitDisplaySurfaceWindow(id: UUID(), content: .audio(DisplayAudio(
            url: FileManager.default.temporaryDirectory.appendingPathComponent("missing.wav"))),
            title: "Audio", policy: .standard(), after: nil, onClosed: { _ in })
        let session = try XCTUnwrap(window.audioSession)
        window.close()
        XCTAssertTrue(session.released)
        XCTAssertNil(window.audioSession)
        XCTAssertFalse(window.seekAudio(seconds: 0, span: nil))
    }

    /// Transcript words over the highlight, and the unplayed waveform bars, at 1x WCAG contrast.
    func testHighlightAndWaveformContrast() throws {
        typealias Light = SoftmaxDesignTokens.Light
        typealias Dark = SoftmaxDesignTokens.Dark
        for (ink, muted, accent, background) in [(Light.ink, Light.muted, Light.accent, Light.background),
                                                 (Dark.ink, Dark.muted, Dark.accent, Dark.background)] {
            func rgb(_ color: Color) throws -> [Double] {
                let value = try XCTUnwrap(NSColor(color).usingColorSpace(.sRGB))
                return [value.redComponent, value.greenComponent, value.blueComponent].map(Double.init)
            }
            func luminance(_ parts: [Double]) -> Double {
                let linear = parts.map { $0 <= 0.04045 ? $0 / 12.92 : pow(($0 + 0.055) / 1.055, 2.4) }
                return 0.2126 * linear[0] + 0.7152 * linear[1] + 0.0722 * linear[2]
            }
            func contrast(_ a: [Double], _ b: [Double]) -> Double {
                (max(luminance(a), luminance(b)) + 0.05) / (min(luminance(a), luminance(b)) + 0.05)
            }
            let base = try rgb(background)
            let highlight = zip(try rgb(accent), base).map { $0 * 0.16 + $1 * 0.84 }
            XCTAssertGreaterThanOrEqual(contrast(try rgb(ink), highlight), 4.5)
            XCTAssertGreaterThanOrEqual(contrast(try rgb(muted), base), 3)
            XCTAssertGreaterThanOrEqual(contrast(try rgb(accent), base), 3)
        }
    }

    func testControlsStayInsideTheWindowAtEveryTextSize() async throws {
        let session = session(wave)
        defer { session.stopAndRelease() }
        await session.loading?.value
        let controls: [AudioSurfaceElement] = [.back, .play, .forward] + AudioSurfaceSession.rates.map { .speed($0) }
        for appearance in [NSAppearance.Name.aqua, .darkAqua] {
            for size in [NSSize(width: 320, height: 240), NSSize(width: 960, height: 640)] {
                for scale in [1.0, 1.3, 1.6] {
                    let label = "\(appearance.rawValue) \(size) \(scale)"
                    var frames: [AudioSurfaceElement: CGRect] = [:]
                    let host = NSHostingView(rootView: AudioSurfaceView(session: session, onFrame: { frames[$0] = $1 })
                        .softmaxFont(SoftmaxDesignTokens.fontBody)
                        .environment(\.softmaxTextScale, scale))
                    host.sizingOptions = []
                    let window = NSWindow(contentRect: NSRect(origin: .zero, size: size),
                                          styleMask: [.borderless], backing: .buffered, defer: false)
                    window.isReleasedWhenClosed = false
                    window.appearance = NSAppearance(named: appearance)
                    window.contentView = host
                    defer { window.contentView = nil; window.close() }
                    host.frame = NSRect(origin: .zero, size: size)
                    window.orderBack(nil)
                    for _ in 0..<100 where frames.count < controls.count + 2 {
                        host.layoutSubtreeIfNeeded()
                        try await Task.sleep(for: .milliseconds(20))
                    }
                    try await Task.sleep(for: .milliseconds(100))
                    for element in controls + [.waveform] {
                        let frame = try XCTUnwrap(frames[element], "\(label) \(element)")
                        XCTAssertGreaterThan(frame.width, 0, "\(label) \(element)")
                        XCTAssertGreaterThanOrEqual(frame.minX, -0.5, "\(label) \(element)")
                        XCTAssertLessThanOrEqual(frame.maxX, size.width + 0.5, "\(label) \(element)")
                    }
                    for (index, first) in controls.enumerated() {
                        for second in controls.dropFirst(index + 1) {
                            let overlap = try XCTUnwrap(frames[first]).insetBy(dx: 0.5, dy: 0.5)
                                .intersection(try XCTUnwrap(frames[second]))
                            XCTAssertTrue(overlap.isEmpty, "\(label): \(first) overlaps \(second)")
                        }
                    }
                    let transcript = try XCTUnwrap(frames[.transcript], label)
                    XCTAssertGreaterThanOrEqual(transcript.height, 90, label)
                }
            }
        }
    }
}

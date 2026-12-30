#if os(macOS)
import Foundation
import FaceAudioKit

@MainActor protocol HandsFreePCMSource: CapturePCMSource {
    var renderedPlaybackFrames: UInt64 { get }
    func enqueuePlayback(_ samples: [Int16]) throws
    func flushPlayback()
}
extension FaceAudioKit: HandsFreePCMSource {}

/// One VoiceProcessingIO graph for both capture and rendered audio (AEC reference).
/// Playback stop/flush never stops capture; only the trusted local owner can start it.
@MainActor public final class HandsFreeDuplex: FacePlaybackDevice {
    private let kit: any HandsFreePCMSource
    // Keep the playback clock selected even if the underlying graph has failed.
    // The owner must sample it before stopCapture relinquishes playback ownership.
    public private(set) var ownsPlayback = false
    private var timer: Task<Void, Never>?
    private var completions: [(UInt64, @MainActor () -> Void)] = []
    private var scheduled: UInt64 = 0
    private var baseline: UInt64 = 0
    private var graph: UInt64 = 0
    private var samples = 0
    private var origin = 0.0
    public var onFrame: ((PCMFrame) -> Void)?
    public var onFailure: (() -> Void)?
    public var onOutputChange: (@MainActor () -> Void)?
    public var isRunning: Bool { kit.isRunning }
    public var renderedFrames: Int64 { Int64(kit.renderedPlaybackFrames - baseline) }
    public convenience init() {
        self.init(kit: FaceAudioKit(configuration: .init(requiresEchoCancellation: true)))
    }
    init(kit: any HandsFreePCMSource) { self.kit = kit }
    public func startCapture() throws {
        try kit.startCapture()
        ownsPlayback = true
        graph = kit.graphGeneration; samples = 0; origin = ProcessInfo.processInfo.systemUptime
        baseline = kit.renderedPlaybackFrames; scheduled = 0
        kit.observeCapture { [weak self] in self?.poll() }
        timer = Task { [weak self] in
            while !Task.isCancelled {
                do { try await Task.sleep(for: .milliseconds(20)) } catch { return }
                self?.poll()
            }
        }
    }
    public func stopCapture() {
        timer?.cancel(); timer = nil; kit.observeCapture(nil)
        completions = []; kit.stopCapture(); kit.releaseParkedGraph()
        ownsPlayback = false
    }
    private func fail() {
        timer?.cancel(); timer = nil; kit.observeCapture(nil) // No more capture delivery or re-entry.
        // The owner mutes and truncates, and any remaining playback is stopped, while this
        // graph's clock is still selected. All synchronous; the graph is released last.
        onFailure?()
        onOutputChange?()
        stopCapture() // Still closes the microphone if the owner did not.
    }
    private func poll() {
        guard kit.isRunning, !kit.captureFailed, kit.graphGeneration == graph else {
            fail(); return
        }
        let pcm = kit.readCapture(maximumFrames: 2400)
        if !pcm.isEmpty {
            let frame = PCMFrame(samples: pcm.map { Float($0) / 32768 }, sampleRate: 24000,
                                 timestamp: origin + Double(samples) / 24000)
            samples += pcm.count; onFrame?(frame)
        }
        let played = kit.renderedPlaybackFrames
        let done = completions.prefix { $0.0 <= played }
        let callbacks = done.map { $0.1 }
        completions.removeFirst(done.count)
        for callback in callbacks { callback() }
    }
    public func schedule(_ frame: PCMFrame, completion: @escaping @MainActor () -> Void) throws {
        guard isRunning, frame.sampleRate == 24000 else { throw FacePlaybackError.invalidPCM }
        try kit.enqueuePlayback(frame.samples.map { Int16(max(-32768, min(32767, Int($0 * 32768)))) })
        scheduled += UInt64(frame.samples.count)
        completions.append((baseline + scheduled, completion))
    }
    public func stop() { flush() }
    public func flush() {
        kit.flushPlayback(); completions = []; scheduled = 0; baseline = kit.renderedPlaybackFrames
    }
}

/// The app's renderer keeps one device identity while native capture mode changes.
@MainActor public final class CaptureModePlayback: FacePlaybackDevice {
    private let ptt = EngineFacePlayback()
    public let duplex: HandsFreeDuplex
    public var onOutputChange: (@MainActor () -> Void)?
    private var device: any FacePlaybackDevice { duplex.ownsPlayback ? duplex : ptt }
    public convenience init() { self.init(duplex: HandsFreeDuplex()) }
    init(duplex: HandsFreeDuplex) {
        self.duplex = duplex
        ptt.onOutputChange = { [weak self] in self?.onOutputChange?() }
        duplex.onOutputChange = { [weak self] in self?.onOutputChange?() }
    }
    public var renderedFrames: Int64 { device.renderedFrames }
    public func schedule(_ frame: PCMFrame, completion: @escaping @MainActor () -> Void) throws {
        try device.schedule(frame, completion: completion)
    }
    public func stop() { ptt.stop(); duplex.stop() }
    public func flush() { device.flush() }
}
#endif

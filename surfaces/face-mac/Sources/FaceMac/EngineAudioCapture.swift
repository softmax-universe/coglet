import Foundation
#if os(macOS)
import FaceAudioKit
#endif

/// Adapter seam for the Face lane's 24 kHz mono PCM16 duplex kit.
@MainActor protocol CapturePCMSource: AnyObject {
    var isRunning: Bool { get }
    var graphGeneration: UInt64 { get }
    var captureFailed: Bool { get }
    var inputPeak: Float { get }
    func startCapture() throws
    func stopCapture()
    func readCapture(maximumFrames: Int) -> [Int16]
    /// Registers a main-actor wakeup invoked when capture PCM is queued.
    func observeCapture(_ handler: (@MainActor () -> Void)?)
    /// Tears down a stopped graph that was kept for the next start.
    func releaseParkedGraph()
}
extension CapturePCMSource {
    func observeCapture(_ handler: (@MainActor () -> Void)?) {}
}
#if os(macOS)
extension FaceAudioKit: CapturePCMSource {}
#endif

/// Buffers an utterance above the reusable FaceAudioKit; owns no AVAudioEngine.
/// Float32 frames preserve the kit's canonical mono 24 kHz PCM timebase.
@MainActor public final class EngineAudioCapture: AudioCapture {
    public let frames: AsyncStream<PCMFrame>
    private let continuation: AsyncStream<PCMFrame>.Continuation
    private let source: any CapturePCMSource
    private let now: () -> TimeInterval
    private let automaticPolling: Bool
    private var poller: Task<Void, Never>?
    private let retainsUtterance: Bool
    private var captured: [PCMFrame] = []
    private var startedAt: TimeInterval = 0
    private var sampleCount = 0
    private var generation: UInt64?
    public private(set) var captureFailed = false
    public var inputLevel: Float { generation == nil ? 0 : source.inputPeak }

    #if os(macOS)
    public convenience init() {
        // Push-to-talk is half-duplex (playback is stopped before capture), so
        // skip VoiceProcessingIO and the output graph: their cold start clips
        // the first ~800 ms of speech.
        self.init(source: FaceAudioKit(configuration: .init(echoCancellation: false, captureOnly: true)))
    }
    #endif
    init(source: any CapturePCMSource, automaticPolling: Bool = true, retainsUtterance: Bool = true,
         now: @escaping () -> TimeInterval = { ProcessInfo.processInfo.systemUptime }) {
        self.source = source; self.automaticPolling = automaticPolling; self.now = now
        self.retainsUtterance = retainsUtterance
        (frames, continuation) = AsyncStream.makeStream(bufferingPolicy: .bufferingNewest(8))
    }
    public func start() throws {
        _ = stop(); captured = []; sampleCount = 0; captureFailed = false
        try source.startCapture()
        startedAt = now(); generation = source.graphGeneration
        if automaticPolling {
            // Frames are pushed by the capture queue; the slower poll only
            // detects graph failure/rebuild when no frames arrive.
            source.observeCapture { [weak self] in self?.poll() }
            poller = Task { [weak self] in
                while !Task.isCancelled {
                    try? await Task.sleep(for: .milliseconds(50))
                    guard !Task.isCancelled, self != nil else { return }
                    self?.poll()
                }
            }
        }
    }
    func poll() {
        guard let generation else { return }
        // Initial route/codec negotiation (notably Bluetooth HFP) can rebuild
        // the graph before any PCM arrives. No utterance has been buffered yet.
        if sampleCount == 0, source.isRunning, !source.captureFailed,
           source.graphGeneration != generation {
            self.generation = source.graphGeneration
        }
        // Once PCM is buffered, a rebuild can switch devices or drop samples:
        // cancel rather than stitch a different microphone into the utterance.
        guard source.isRunning, !source.captureFailed, source.graphGeneration == self.generation else {
            captureFailed = true; source.stopCapture(); self.generation = nil
            poller?.cancel(); poller = nil; source.observeCapture(nil); captured = []; return
        }
        while !retainsUtterance || sampleCount < 24_000 * 120 {
            let samples = source.readCapture(maximumFrames: retainsUtterance ? min(24_000, 24_000 * 120 - sampleCount) : 24_000)
            if samples.isEmpty { break }
            let frame = PCMFrame(samples: samples.map { Float($0) / 32768 }, sampleRate: 24000,
                timestamp: startedAt + Double(sampleCount) / 24000)
            sampleCount += samples.count
            if retainsUtterance { captured.append(frame) }
            continuation.yield(frame)
        }
    }
    public func stop() -> [PCMFrame] {
        poller?.cancel(); poller = nil
        source.observeCapture(nil)
        poll() // Drain the final queued frames before FaceAudioKit discards its queue.
        source.stopCapture(); generation = nil
        let result = captured; captured = []
        return captureFailed ? [] : result
    }
    /// Only a stopped graph is parked, so this never interrupts a running capture.
    public func discardParkedGraph() { source.releaseParkedGraph() }
}

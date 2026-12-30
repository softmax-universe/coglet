import Foundation

/// Device boundary. Completion must mean rendered, not merely scheduled.
@MainActor public protocol FacePlaybackDevice: AnyObject {
    var renderedFrames: Int64 { get }
    func schedule(_ frame: PCMFrame, completion: @escaping @MainActor () -> Void) throws
    /// Synchronous native stop and queue flush; never awaits a runtime action.
    func stop()
    /// Flushes like `stop`, but more speech may follow: the output may stay ready for it.
    func flush()
    /// Called when the output device changes: scheduled audio may then never complete.
    var onOutputChange: (@MainActor () -> Void)? { get set }
}
public extension FacePlaybackDevice {
    func flush() { stop() }
    /// For devices whose output never changes.
    var onOutputChange: (@MainActor () -> Void)? { get { nil } set {} }
}
public enum FacePlaybackError: Error { case stale, invalidPCM, capacity }

/// TTS PCM consumer. The caller owns synthesis, grants, action outcomes and deadlines.
/// A token fences every synthesis callback; stop is terminal for that token.
@MainActor public final class FaceSpeechSink {
    private let device: any FacePlaybackDevice
    private var token: UUID?
    private var pending = 0
    private var ended = false
    private var rate: Double?
    private var scheduled: Int64 = 0
    private var envelopes: [(end: Int64, level: Double, cues: VoiceCues)] = []
    private var analyzer = VoiceCueAnalyzer()
    public private(set) var cues = VoiceCues()
    public private(set) var level: Double = 0
    public var active: Bool { token != nil }
    /// The token that an output change ended. Its producer may continue on a new one.
    public private(set) var lostToken: UUID?
    public var onChange: (() -> Void)?
    public var onFinish: ((_ cancelled: Bool) -> Void)?
    public init(device: any FacePlaybackDevice) {
        self.device = device
        device.onOutputChange = { [weak self] in
            guard let self, active else { return }
            lostToken = token
            stop()
        }
    }
    public func begin() -> UUID {
        if active { stop() } else { device.flush(); clear() }
        let value = UUID(); token = value; return value
    }
    public func enqueue(_ frame: PCMFrame, token: UUID) throws {
        guard self.token == token, !ended else { throw FacePlaybackError.stale }
        guard frame.sampleRate.isFinite, (8000...192000).contains(frame.sampleRate),
              !frame.samples.isEmpty, frame.samples.allSatisfy({ $0.isFinite && abs($0) <= 1 }),
              rate == nil || rate == frame.sampleRate else { throw FacePlaybackError.invalidPCM }
        // Bound both memory and native scheduled audio; producers must apply backpressure.
        let unheard = scheduled - max(0, device.renderedFrames)
        guard frame.samples.count <= Int(frame.sampleRate),
              unheard + Int64(frame.samples.count) <= Int64(frame.sampleRate * 10),
              pending < 512,
              envelopes.count + Int(ceil(Double(frame.samples.count) / (frame.sampleRate * 0.02))) <= 2048 else { throw FacePlaybackError.capacity }
        rate = frame.sampleRate
        // Follow the rendered cursor, not synthesis delivery/chunk boundaries.
        let window = max(1, Int(frame.sampleRate * 0.02))
        for start in stride(from: 0, to: frame.samples.count, by: window) {
            let samples = frame.samples[start..<min(start + window, frame.samples.count)]
            let hints = analyzer.analyze(samples, sampleRate: frame.sampleRate)
            let rms = sqrt(samples.reduce(0.0) { $0 + Double($1) * Double($1) } / Double(samples.count))
            scheduled += Int64(samples.count)
            envelopes.append((scheduled, rms, hints))
        }
        pending += 1
        do {
            try device.schedule(frame) { [weak self] in
                guard let self, self.token == token else { return }
                self.pending -= 1
                self.tick(); self.completeIfDrained()
            }
        } catch { stop(); throw error }
    }
    public func finish(token: UUID) throws {
        guard self.token == token else { throw FacePlaybackError.stale }
        ended = true; completeIfDrained()
    }
    public func tick() {
        let position = max(0, device.renderedFrames)
        envelopes.removeAll { $0.end <= position }
        level = position > 0 ? envelopes.first?.level ?? 0 : 0
        cues = position > 0 ? envelopes.first?.cues ?? VoiceCues() : VoiceCues()
        onChange?()
    }
    public func stop() {
        let wasActive = active
        token = nil // Fence callbacks before native stop can deliver them.
        device.stop(); clear()
        onChange?()
        if wasActive { onFinish?(true) }
    }
    private func clear() {
        pending = 0; ended = false; rate = nil; scheduled = 0; envelopes.removeAll(); level = 0
        analyzer = VoiceCueAnalyzer(); cues = VoiceCues()
    }
    private func completeIfDrained() {
        guard active, ended, pending == 0 else { return }
        token = nil; device.flush(); clear(); onChange?(); onFinish?(false)
    }
}

/// Runs `end` once nothing has called `hold` for `delay` after the latest `release`.
@MainActor final class Linger {
    private let delay: Duration
    private let end: @MainActor () -> Void
    private var pending: Task<Void, Never>?
    init(for delay: Duration, end: @escaping @MainActor () -> Void) { self.delay = delay; self.end = end }
    deinit { pending?.cancel() }
    func hold() { pending?.cancel(); pending = nil }
    func release() {
        hold()
        pending = Task { [weak self, delay] in
            try? await Task.sleep(for: delay)
            guard !Task.isCancelled, let self else { return }
            pending = nil; end()
        }
    }
}

#if os(macOS)
@preconcurrency import AVFoundation

/// AVAudioPlayerNode stop() flushes all scheduled buffers locally.
/// Restarting the engine costs about 50 ms of main thread and silence, so between spoken
/// sentences it stays on. stop() still ends it at once: the microphone may open next.
@MainActor public final class EngineFacePlayback: FacePlaybackDevice {
    private let engine = AVAudioEngine()
    private let player = AVAudioPlayerNode()
    private var rate: Double?
    private let linger: Linger
    public var onOutputChange: (@MainActor () -> Void)?
    nonisolated(unsafe) private var observer: (any NSObjectProtocol)?
    public init() {
        linger = Linger(for: .seconds(5)) { [engine] in engine.stop() }
        engine.attach(player)
        // macOS stops the engine when the output device changes, e.g. with headphones.
        observer = NotificationCenter.default.addObserver(forName: .AVAudioEngineConfigurationChange,
                                                          object: engine, queue: nil) { [weak self] _ in
            Task { @MainActor [weak self] in self?.outputChanged() }
        }
    }
    deinit { if let observer { NotificationCenter.default.removeObserver(observer) } }
    private func outputChanged() {
        rate = nil // The next schedule connects the player to the new output.
        onOutputChange?()
    }
    public var renderedFrames: Int64 {
        guard let time = player.lastRenderTime, let position = player.playerTime(forNodeTime: time) else { return 0 }
        return max(0, position.sampleTime)
    }
    public func schedule(_ frame: PCMFrame, completion: @escaping @MainActor () -> Void) throws {
        guard let format = AVAudioFormat(standardFormatWithSampleRate: frame.sampleRate, channels: 1),
              let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(frame.samples.count)),
              let data = buffer.floatChannelData else { throw FacePlaybackError.invalidPCM }
        if rate != frame.sampleRate {
            guard !player.isPlaying else { throw FacePlaybackError.invalidPCM }
            engine.stop() // Never rewire a running graph.
            engine.connect(player, to: engine.mainMixerNode, format: format); rate = frame.sampleRate
        }
        buffer.frameLength = buffer.frameCapacity
        frame.samples.withUnsafeBufferPointer { source in data[0].update(from: source.baseAddress!, count: source.count) }
        linger.hold()
        if !engine.isRunning { try engine.start() }
        player.scheduleBuffer(buffer, completionCallbackType: .dataPlayedBack) { _ in
            Task { @MainActor in completion() }
        }
        if !player.isPlaying { player.play() }
    }
    public func stop() { linger.hold(); player.stop(); engine.stop() }
    public func flush() {
        player.stop()
        if engine.isRunning { linger.release() }
    }
}
#endif

import AVFoundation
import CAudioRing
import os

public struct AudioConfiguration: Equatable, Sendable {
    public var inputUID: String?
    public var outputUID: String?
    public var echoCancellation = true
    /// Half-duplex capture only: no output node, source node, mixer or
    /// VoiceProcessingIO. Avoids the slow duplex/AEC graph construction for
    /// push-to-talk, which never plays audio while the microphone is open.
    public var captureOnly = false
<<<<<<< 771f8fcff00e99b947604c8948115d989cb0e573
    /// Hands-free must fail closed on routes without hardware AEC, including Bluetooth.
    public var requireEchoCancellation = false
    public init(inputUID: String? = nil, outputUID: String? = nil, echoCancellation: Bool = true,
                captureOnly: Bool = false, requireEchoCancellation: Bool = false) {
        self.inputUID = inputUID; self.outputUID = outputUID
        self.echoCancellation = echoCancellation
        self.captureOnly = captureOnly
        self.requireEchoCancellation = requireEchoCancellation
=======
    public var requiresEchoCancellation = false
    public init(inputUID: String? = nil, outputUID: String? = nil, echoCancellation: Bool = true,
                captureOnly: Bool = false, requiresEchoCancellation: Bool = false) {
        self.inputUID = inputUID; self.outputUID = outputUID
        self.echoCancellation = echoCancellation
        self.captureOnly = captureOnly
        self.requiresEchoCancellation = requiresEchoCancellation
>>>>>>> a895900830bdd5c3aa8825af7cead62a68307e33
    }
}

@MainActor protocol DuplexEngine: AnyObject {
    func start(configuration: AudioConfiguration, capture: PCMQueue, playback: PCMQueue,
               changed: @escaping @MainActor @Sendable () -> Void) throws
    func stop()
    /// True when a started graph can be paused and resumed without rebuilding
    /// AVAudioEngine/VoiceProcessingIO. Defaults to false (always rebuild).
    var canResume: Bool { get }
    /// Stops all hardware I/O but keeps the prepared graph for resume().
    func pause()
    func resume() throws
}
extension DuplexEngine {
    var canResume: Bool { false }
    func pause() { stop() }
    func resume() throws { throw FaceAudioError.aecUnavailable }
}

/// Coalesces capture-thread writes into one main-actor wakeup so the capture
/// consumer reacts to queued PCM immediately instead of on a polling interval.
final class CaptureSignal: @unchecked Sendable {
    private let pending = OSAllocatedUnfairLock(initialState: false)
    private let handler: @MainActor @Sendable () -> Void
    init(_ handler: @escaping @MainActor @Sendable () -> Void) { self.handler = handler }
    func fire() {
        let first = pending.withLock { flag -> Bool in
            if flag { return false }
            flag = true; return true
        }
        guard first else { return }
        Task { @MainActor [self] in
            pending.withLock { $0 = false }
            handler()
        }
    }
}

/// Public calls are serialized on the main actor; audio callbacks never enter it.
/// Enqueue/capture PCM is always mono signed PCM16 at 24 kHz.
@MainActor public final class FaceAudioKit {
    public private(set) var configuration: AudioConfiguration
    public private(set) var isRunning = false
    public private(set) var graphGeneration: UInt64 = 0
    public private(set) var lastError: Error?
    /// Invoked on the main actor when readCapture detects a voice-state change.
    public var onVoiceActivity: ((Bool) -> Void)?
    public var duckingGain: Float = 0.25
    public var duckingEnabled = false
    private var vad = EnergyVAD()
    private var speaking = false
    private var capture: PCMQueue?
    private var playback: PCMQueue?
    private var engine: (any DuplexEngine)?
    private var completedFrames: UInt64 = 0
    private var playedBaseline: UInt64 = 0
    /// A stopped (no hardware I/O) graph kept for the next press.
    private var parked: (engine: any DuplexEngine, capture: PCMQueue, playback: PCMQueue)?
    private var captureHandler: (@MainActor () -> Void)?
    private let factory: () -> any DuplexEngine
    private let permission: () -> Bool

    public convenience init(configuration: AudioConfiguration = .init()) {
        self.init(configuration: configuration, factory: { AVDuplexEngine() },
                  permission: { MicrophonePermission.status == .authorized })
    }
    init(configuration: AudioConfiguration = .init(), factory: @escaping () -> any DuplexEngine,
         permission: @escaping () -> Bool) {
        self.configuration = configuration; self.factory = factory; self.permission = permission
    }
    /// Called on the main actor soon after capture PCM is queued (coalesced).
    public func observeCapture(_ handler: (@MainActor () -> Void)?) { captureHandler = handler }
    public var hasParkedGraph: Bool { parked != nil }
    /// Tears down any parked graph (route/AEC change, shutdown).
    public func releaseParkedGraph() {
        guard let parked else { return }
        self.parked = nil
        parked.engine.stop()
    }
    public func startCapture() throws {
        guard !isRunning else { return }
        guard permission() else { throw FaceAudioError.permissionDenied }
        if let reuse = parked {
            parked = nil
            fa_clear_failed(reuse.capture.raw)
            reuse.capture.flush(); reuse.playback.flush()
            graphGeneration &+= 1
            do {
                try reuse.engine.resume()
                capture = reuse.capture; playback = reuse.playback; engine = reuse.engine
                playedBaseline = fa_played(reuse.playback.raw)
                isRunning = true; lastError = nil
                return
            } catch { reuse.engine.stop() }
        }
        let input = try PCMQueue(capacity: 24000 * 4)
        let output = try PCMQueue(capacity: 24000 * 30)
        let signal = CaptureSignal { [weak self] in self?.captureHandler?() }
        input.onWrite = { signal.fire() }
        let graph = factory()
        graphGeneration &+= 1
        do {
            try graph.start(configuration: configuration, capture: input, playback: output) { [weak self, weak graph] in
                guard let self, let graph else { return }
                // A route/format change while parked invalidates the prepared graph.
                if let parked = self.parked, (parked.engine as AnyObject) === graph { self.releaseParkedGraph(); return }
                guard self.isRunning, let live = self.engine, (live as AnyObject) === graph else { return }
                self.stopCapture(); self.releaseParkedGraph()
                do { try self.startCapture() } catch { self.lastError = error }
            }
            capture = input; playback = output; engine = graph
            playedBaseline = 0
            isRunning = true; lastError = nil
        } catch { graph.stop(); lastError = error; throw error }
    }
    /// Stops both I/O directions and discards unheard playback. No microphone remains active.
    public func stopCapture() {
        graphGeneration &+= 1
        playback?.flush()
        if let playback { completedFrames += fa_played(playback.raw) - playedBaseline }
        // Park a resumable graph (hardware I/O paused, mic closed) so the next
        // press skips AVAudioEngine/VoiceProcessingIO construction.
        if let engine, let capture, let playback, engine.canResume {
            engine.pause()
            parked = (engine, capture, playback)
        } else { engine?.stop() }
        engine = nil; capture = nil; playback = nil; isRunning = false
        vad = EnergyVAD()
        if speaking { speaking = false; onVoiceActivity?(false) }
    }
    /// Changing a route/AEC setting rebuilds the graph and drops queued audio.
    public func selectDevices(_ configuration: AudioConfiguration) throws {
        let restart = isRunning
        stopCapture(); releaseParkedGraph(); self.configuration = configuration
        if restart { try startCapture() }
    }
    public func enqueuePlayback(_ samples: [Int16]) throws {
        guard let playback else { throw FaceAudioError.invalidFormat }
        guard samples.withUnsafeBufferPointer({ playback.write($0) }) else { throw FaceAudioError.queueFull }
    }
    public func flushPlayback() { playback?.flush() }
    /// Frames actually handed to the output graph (silence/underruns excluded),
    /// not a hardware acoustic timestamp. Monotonic over graph rebuilds/flushes.
    public var renderedPlaybackFrames: UInt64 {
        completedFrames + (playback.map { fa_played($0.raw) - playedBaseline } ?? 0)
    }
    public var playbackPosition: TimeInterval {
        Double(renderedPlaybackFrames) / 24000
    }
    public var inputPeak: Float { capture.map { fa_peak($0.raw) } ?? 0 }
    public var outputPeak: Float { playback.map { fa_peak($0.raw) } ?? 0 }
    public var captureFailed: Bool { capture.map { fa_failed($0.raw) } ?? false }
    public func readCapture(maximumFrames: Int = 2400) -> [Int16] {
        guard let capture, maximumFrames > 0 else { return [] }
        var samples = [Int16](repeating: 0, count: min(maximumFrames, 96000))
        let n = samples.withUnsafeMutableBufferPointer { fa_read(capture.raw, $0.baseAddress, $0.count) }
        samples.removeLast(samples.count - n)
        let active = vad.process(samples)
        if let playback { fa_gain(playback.raw, duckingEnabled && active ? duckingGain : 1) }
        if active != speaking { speaking = active; onVoiceActivity?(active) }
        return samples
    }
}

// Each graph owns its queues/converter. Old in-flight callbacks can never write
// into a replacement graph, even after an asynchronous configuration notification.
private final class CapturePath: @unchecked Sendable {
    let queue: PCMQueue
    let converter: CaptureConverter
    init(queue: PCMQueue, converter: CaptureConverter) { self.queue = queue; self.converter = converter }
    func receive(_ buffer: AVAudioPCMBuffer) {
        do {
            let samples = try converter.convert(buffer)
            fa_measure(queue.raw, samples.baseAddress, samples.count)
            if queue.write(samples) { queue.onWrite?() } else { fa_fail(queue.raw) }
        } catch { fa_fail(queue.raw) }
    }
}

// Construct the actual AVFoundation callbacks outside any actor context. The SDK
// block aliases are not Sendable; keep explicit Sendable types until installation
// so calling these factories from MainActor cannot infer MainActor callbacks.
// Capture conversion remains confined to the one serial tap for this graph.
enum AudioCallbacks {
    typealias Render = @Sendable (UnsafeMutablePointer<ObjCBool>, UnsafePointer<AudioTimeStamp>,
                                  AVAudioFrameCount, UnsafeMutablePointer<AudioBufferList>) -> OSStatus
    typealias Tap = @Sendable (AVAudioPCMBuffer, AVAudioTime) -> Void

    nonisolated static func render(playback: PCMQueue) -> Render {
        { @Sendable silence, _, frames, buffers in
            let list = UnsafeMutableAudioBufferListPointer(buffers)
            guard let data = list[0].mData else { return noErr }
            let n = fa_render(playback.raw, data.assumingMemoryBound(to: Float.self), Int(frames), 1)
            silence.pointee = ObjCBool(n == 0)
            return noErr
        }
    }

    nonisolated static func tap(capture: PCMQueue, format: AVAudioFormat) throws -> Tap {
        let path = CapturePath(queue: capture, converter: try CaptureConverter(format: format))
        return { @Sendable buffer, _ in path.receive(buffer) }
    }
}

// RAII owns hardware/observer cleanup even if the caller releases the kit
// without explicitly stopping. Queue/converter captures outlive in-flight calls.
private final class GraphLifetime: @unchecked Sendable {
    let engine = AVAudioEngine()
    var observer: NSObjectProtocol?
    var tapped = false
    func stop() {
        if let observer { NotificationCenter.default.removeObserver(observer); self.observer = nil }
        engine.stop()
        if tapped { engine.inputNode.removeTap(onBus: 0); tapped = false }
        engine.reset()
    }
    deinit { stop() }
}

// Reading mainMixerNode lazily connects it to the output and can invalidate the
// output's hardware format (0 Hz / 0 channels with VoiceProcessingIO). Capture
// and validate that format before any mixer access, never after graph mutation.
enum AudioOutputFormat {
    static func capture(from engine: AVAudioEngine, useAEC: Bool) throws -> AVAudioFormat {
        let format = engine.outputNode.outputFormat(forBus: 0)
        if useAEC { try validate(format) }
        return format
    }

    static func validate(_ format: AVAudioFormat) throws {
        guard format.sampleRate > 0, format.channelCount > 0 else {
            throw FaceAudioError.aecUnavailable
        }
    }

    static func connect(_ format: AVAudioFormat, in engine: AVAudioEngine) throws {
        // Also protect this boundary if a caller supplies an uncaptured format:
        // AVAudioEngine.connect raises an Objective-C exception, not Swift Error.
        try validate(format)
        engine.connect(engine.mainMixerNode, to: engine.outputNode, format: format)
        guard format == engine.outputNode.inputFormat(forBus: 0) else {
            throw FaceAudioError.aecUnavailable
        }
    }
}

@MainActor private final class AVDuplexEngine: DuplexEngine {
    private let lifetime = GraphLifetime()
    private var engine: AVAudioEngine { lifetime.engine }
    func start(configuration: AudioConfiguration, capture: PCMQueue, playback: PCMQueue,
               changed: @escaping @MainActor @Sendable () -> Void) throws {
        if configuration.captureOnly {
            try startCaptureOnly(configuration: configuration, capture: capture, changed: changed)
            return
        }
        try AudioDevices.select(configuration.inputUID, input: true, engine: engine)
        try AudioDevices.select(configuration.outputUID, input: false, engine: engine)
        let input = engine.inputNode
        usedBluetooth = try AudioDevices.usesBluetooth(
            inputUID: configuration.inputUID, outputUID: configuration.outputUID)
        let useAEC = configuration.echoCancellation && !usedBluetooth
<<<<<<< 771f8fcff00e99b947604c8948115d989cb0e573
        if configuration.requireEchoCancellation && !useAEC { throw FaceAudioError.aecUnavailable }
=======
        if configuration.requiresEchoCancellation && !useAEC { throw FaceAudioError.aecUnavailable }
>>>>>>> a895900830bdd5c3aa8825af7cead62a68307e33
        try input.setVoiceProcessingEnabled(useAEC)
        if useAEC && (!input.isVoiceProcessingEnabled || !engine.outputNode.isVoiceProcessingEnabled) {
            throw FaceAudioError.aecUnavailable
        }
        let deviceFormat = input.outputFormat(forBus: 0)
        let outputFormat = try AudioOutputFormat.capture(from: engine, useAEC: useAEC)
        let tap = try AudioCallbacks.tap(capture: capture, format: deviceFormat)
        guard let speechFormat = AVAudioFormat(standardFormatWithSampleRate: 24000, channels: 1) else {
            throw FaceAudioError.invalidFormat
        }
        let source = AVAudioSourceNode(format: speechFormat, renderBlock: AudioCallbacks.render(playback: playback))
        engine.attach(source)
        engine.connect(source, to: engine.mainMixerNode, format: speechFormat)
        if useAEC { try AudioOutputFormat.connect(outputFormat, in: engine) }
        input.installTap(onBus: 0, bufferSize: 1024, format: deviceFormat, block: tap)
        lifetime.tapped = true
        engine.prepare()
        try engine.start()
        lifetime.observer = NotificationCenter.default.addObserver(forName: .AVAudioEngineConfigurationChange,
                                                          object: engine, queue: nil) { _ in
            Task { @MainActor in changed() }
        }
        started = true
    }
    /// Input-only graph: never touches outputNode/mixer or VoiceProcessingIO.
    private func startCaptureOnly(configuration: AudioConfiguration, capture: PCMQueue,
                                  changed: @escaping @MainActor @Sendable () -> Void) throws {
        try AudioDevices.select(configuration.inputUID, input: true, engine: engine)
        let input = engine.inputNode
        usedBluetooth = try AudioDevices.usesBluetooth(
            inputUID: configuration.inputUID, outputUID: configuration.outputUID)
        let deviceFormat = input.outputFormat(forBus: 0)
        let tap = try AudioCallbacks.tap(capture: capture, format: deviceFormat)
        input.installTap(onBus: 0, bufferSize: 1024, format: deviceFormat, block: tap)
        lifetime.tapped = true
        engine.prepare()
        try engine.start()
        lifetime.observer = NotificationCenter.default.addObserver(forName: .AVAudioEngineConfigurationChange,
                                                          object: engine, queue: nil) { _ in
            Task { @MainActor in changed() }
        }
        started = true
    }
    private var started = false
    private var usedBluetooth = false
    // Pausing HFP releases its SCO link back to A2DP. Starting that paused graph
    // again can run without tap callbacks, so the next press must rebuild it.
    var canResume: Bool { started && lifetime.tapped && !usedBluetooth }
    func pause() { engine.pause() }
    func resume() throws { try engine.start() }
    func stop() { started = false; lifetime.stop() }
}

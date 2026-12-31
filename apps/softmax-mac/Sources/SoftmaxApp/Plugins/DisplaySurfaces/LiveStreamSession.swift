import AppKit
import AVFoundation
import ImageIO
import SoftmaxCore

/// One window, one decoder loop and one companion instance. No camera capture or recording.
/// Snapshot frames deliberately avoid AVPlayer's unguarded HLS segment/redirect fetches.
@MainActor final class LiveStreamSession: ObservableObject {
    @Published private(set) var image: NSImage?
    // One bounded slot per independently recoverable subsystem; never a growing error log.
    @Published private(set) var videoFailure: String?
    @Published private(set) var microphoneFailure: String?
    @Published private(set) var audioFailure: String?
    @Published private(set) var controlFailure: String?
    var failures: [String] { [videoFailure, microphoneFailure, audioFailure, controlFailure].compactMap { $0 } }
    var failure: String? { failures.isEmpty ? nil : failures.joined(separator: "\n") }
    @Published private(set) var micActive = false
    @Published private(set) var requestingMic = false
    @Published private(set) var muted = true
    @Published private(set) var ended = false
    let source: LiveStreamSurface
    private var companion: (any LiveStreamCompanion)?
    private var engine: AVAudioEngine?
    private var output: AVAudioPlayerNode?
    private var pendingOutput = 0
    private var outputGeneration = UUID()
    private var frames: Task<Void, Never>?
    private var receive: Task<Void, Never>?
    private var micRequest = UUID()
    private let policy: DisplayURLPolicy
    private let permission: @MainActor () async -> Bool
    typealias Load = @MainActor (URL, DisplayURLPolicy) async throws -> Data
    private let load: Load
    typealias Decode = @Sendable (Data) throws -> PreparedLiveFrame
    private let decode: Decode
    // Native tests use offline rendering and a synthetic input; production uses the device graph.
    typealias StartAudio = @MainActor (AVAudioEngine) throws -> Void
    typealias CaptureInput = @MainActor (AVAudioEngine) throws -> AVAudioNode
    private let startAudio: StartAudio
    private let captureInput: CaptureInput
    private var captureNode: AVAudioNode?

    init(source: LiveStreamSurface, policy: DisplayURLPolicy, companion: (any LiveStreamCompanion)?,
         permission: @escaping @MainActor () async -> Bool = { await AVCaptureDevice.requestAccess(for: .audio) },
         load: Load? = nil, decode: Decode? = nil, startAudio: StartAudio? = nil, captureInput: CaptureInput? = nil) {
        self.source = source; self.policy = policy; self.companion = companion; self.permission = permission
        self.load = load ?? { try await LiveFrameLoader.load($0, policy: $1) }
        self.decode = decode ?? PreparedLiveFrame.decode
        self.startAudio = startAudio ?? { try $0.start() }
        self.captureInput = captureInput ?? { engine in
            let input = engine.inputNode
            try input.setVoiceProcessingEnabled(true)
            return input
        }
    }

    var canTalk: Bool { source.twoWayAudio && companion != nil && !ended }

    func start() {
        guard !ended, frames == nil else { return }
        frames = Task { [weak self, source, policy, load, decode] in
            while !Task.isCancelled {
                do {
                    try source.validate(policy: policy)
                    let data = try await load(source.frameURL, policy)
                    try Task.checkCancellation()
                    // Await each decode before loading again: no queued frames or overlapping raster work.
                    // Detached work captures bytes/decoder only, never the session or its private controls.
                    let work = Task.detached(priority: .utility) {
                        try autoreleasepool { try decode(data) }
                    }
                    let prepared = try await withTaskCancellationHandler {
                        try await work.value
                    } onCancel: {
                        work.cancel()
                    }
                    try Task.checkCancellation()
                    guard let self, !self.ended else { return }
                    let image = NSImage(cgImage: prepared.raster, size: prepared.size)
                    self.image = image; self.videoFailure = nil
                } catch {
                    guard !Task.isCancelled, let self, !self.ended else { return }
                    self.videoFailure = "Live video unavailable"
                }
                do { try await Task.sleep(for: .milliseconds(100)) } catch { return }
            }
        }
        // Drain one bounded packet per tick; no more than four buffers scheduled.
        receive = Task { [weak self] in
            while !Task.isCancelled {
                self?.receivePacket()
                do { try await Task.sleep(for: .milliseconds(10)) } catch { return }
            }
        }
    }

    func setMuted(_ value: Bool) {
        guard !ended else { return }
        muted = value
        if value { releaseOutput() }
    }

    func receivePacket() {
        guard !ended, let packet = companion?.receiveAudio(), packet.isValid, !muted else { return }
        guard pendingOutput < 4 else { return }
        guard let format = AVAudioFormat(standardFormatWithSampleRate: packet.sampleRate, channels: 1),
              let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(packet.samples.count)) else { return }
        buffer.frameLength = buffer.frameCapacity
        packet.samples.withUnsafeBufferPointer { samples in
            if let base = samples.baseAddress { buffer.floatChannelData?[0].update(from: base, count: samples.count) }
        }
        do {
            let engine = audioEngine()
            if output?.outputFormat(forBus: 0).sampleRate != format.sampleRate { releaseOutput() }
            let player: AVAudioPlayerNode
            if let output { player = output }
            else {
                player = AVAudioPlayerNode()
                engine.attach(player); engine.connect(player, to: engine.mainMixerNode, format: format)
                output = player
            }
            // Access/connect the mixer and output graph before the first start.
            if !engine.isRunning { try startAudio(engine) }
            pendingOutput += 1
            let generation = outputGeneration
            player.scheduleBuffer(buffer, completionCallbackType: .dataPlayedBack) { [weak self] _ in
                Task { @MainActor [weak self] in
                    guard let self, self.outputGeneration == generation else { return }
                    self.pendingOutput = max(0, self.pendingOutput - 1)
                }
            }
            player.play()
            audioFailure = nil
        } catch {
            stopMicrophone() // Also discard a partially configured or failed output engine.
            audioFailure = "Room audio unavailable"
        }
    }

    private func releaseOutput() {
        if let output { output.stop(); engine?.detach(output) }
        output = nil
        pendingOutput = 0; outputGeneration = UUID()
    }

    private func audioEngine() -> AVAudioEngine {
        if let engine { return engine }
        let engine = AVAudioEngine()
        // Retain before configuration so every failure path can tear down. Never start an empty graph.
        self.engine = engine
        return engine
    }

    func setTalking(_ enabled: Bool) {
        micRequest = UUID()
        if !enabled { stopMicrophone(); return }
        guard canTalk, !micActive else { return }
        requestingMic = true
        let request = micRequest
        Task { [weak self, permission] in
            let granted = await permission()
            guard let self, !self.ended, self.micRequest == request else { return }
            self.requestingMic = false
            guard granted else { self.microphoneFailure = "Microphone permission denied"; return }
            do {
                let engine = self.audioEngine()
                engine.stop()
                let input = try self.captureInput(engine)
                let format = input.outputFormat(forBus: 0)
                guard format.channelCount > 0, (8000...96000).contains(format.sampleRate) else {
                    throw LiveStreamError.unavailable
                }
                // The realtime callback has no network/companion work. One packet in flight maximum.
                let mailbox = LiveMicMailbox()
                self.mailbox = mailbox
                input.installTap(onBus: 0, bufferSize: 2048, format: format) { buffer, _ in mailbox.offer(buffer) }
                self.captureNode = input // Own the installed tap even if start throws.
                try self.startAudio(engine)
                self.micActive = true
                self.microphoneFailure = nil
                self.send = Task { [weak self] in
                    while !Task.isCancelled {
                        guard let self, self.micActive, !self.ended else { return }
                        if let packet = mailbox.take() { self.companion?.sendAudio(packet) }
                        do { try await Task.sleep(for: .milliseconds(20)) } catch { return }
                    }
                }
            } catch { self.microphoneFailure = "Microphone unavailable"; self.stopMicrophone() }
        }
    }

    private var mailbox: LiveMicMailbox?
    private var send: Task<Void, Never>?
    private func stopMicrophone() {
        requestingMic = false
        send?.cancel(); send = nil
        mailbox?.retire(); mailbox = nil
        captureNode?.removeTap(onBus: 0); captureNode = nil
        micActive = false
        // Release the input device, not merely its tap. Output resumes on the next packet.
        releaseOutput()
        engine?.stop(); engine?.reset(); engine = nil
    }

    func control(_ id: String) {
        guard !ended, source.controls.contains(where: { $0.id == id }) else { return }
        guard let companion else { controlFailure = "Room control unavailable"; return }
        do { try companion.control(id); controlFailure = nil } catch { controlFailure = "Room control unavailable" }
    }

    func end() {
        guard !ended else { return }
        ended = true; micRequest = UUID()
        frames?.cancel(); frames = nil
        receive?.cancel(); receive = nil
        stopMicrophone()
        companion?.end(); companion = nil
        image = nil; muted = true
        videoFailure = nil; microphoneFailure = nil; audioFailure = nil; controlFailure = nil
    }
}

/// One bounded slot; dropping stale capture is preferable to queuing private audio.
private final class LiveMicMailbox: @unchecked Sendable {
    private let lock = NSLock()
    private var packet: LiveStreamAudio?
    private var retired = false
    func offer(_ buffer: AVAudioPCMBuffer) {
        guard buffer.frameLength > 0, buffer.frameLength <= 9600, let data = buffer.floatChannelData else { return }
        let packet = LiveStreamAudio(samples: Array(UnsafeBufferPointer(start: data[0], count: Int(buffer.frameLength))),
                                     sampleRate: buffer.format.sampleRate)
        guard packet.isValid else { return }
        lock.lock(); defer { lock.unlock() }
        if !retired { self.packet = packet }
    }
    func take() -> LiveStreamAudio? {
        lock.lock(); defer { lock.unlock() }
        defer { packet = nil }
        return packet
    }
    func retire() {
        lock.lock(); defer { lock.unlock() }
        retired = true; packet = nil
    }
}

/// Every redirect must stay on the registered origin AND pass the existing display URL policy.
final class LiveFrameRedirectGuard: NSObject, URLSessionTaskDelegate, @unchecked Sendable {
    let url: URL
    let policy: DisplayURLPolicy
    init(url: URL, policy: DisplayURLPolicy) { self.url = url; self.policy = policy }
    static func allows(_ target: URL?, from source: URL, policy: DisplayURLPolicy) -> Bool {
        guard let target else { return false }
        return target.scheme?.lowercased() == source.scheme?.lowercased() &&
            target.host?.lowercased() == source.host?.lowercased() && target.port == source.port &&
            policy.allowsNavigation(to: target)
    }
    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) {
        completionHandler(Self.allows(request.url, from: url, policy: policy) ? request : nil)
    }
}

enum LiveFrameLoader {
    static let maxBytes = 4 * 1024 * 1024
    static func load(_ url: URL, policy: DisplayURLPolicy) async throws -> Data {
        guard policy.allowsNavigation(to: url) else { throw LiveStreamError.denied }
        let config = URLSessionConfiguration.ephemeral
        config.timeoutIntervalForRequest = 5; config.timeoutIntervalForResource = 5
        config.urlCache = nil; config.httpCookieStorage = nil; config.urlCredentialStorage = nil
        let session = URLSession(configuration: config, delegate: LiveFrameRedirectGuard(url: url, policy: policy), delegateQueue: nil)
        defer { session.invalidateAndCancel() }
        let (bytes, response) = try await session.bytes(from: url)
        guard let http = response as? HTTPURLResponse, http.statusCode == 200,
              ["image/jpeg", "image/png"].contains(response.mimeType ?? ""),
              response.expectedContentLength <= maxBytes else { throw URLError(.badServerResponse) }
        var data = Data()
        for try await byte in bytes {
            try Task.checkCancellation()
            guard data.count < maxBytes else { throw URLError(.dataLengthExceedsMaximum) }
            data.append(byte)
        }
        return data
    }
}

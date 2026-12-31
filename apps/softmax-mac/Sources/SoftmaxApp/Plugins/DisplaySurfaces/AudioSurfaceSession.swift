import AVFoundation
import SoftmaxCore
import SwiftUI

/// Owns the audio of one surface. The bytes are admitted and bounded like an image's (every redirect
/// is checked against the policy) and played from memory. `stopAndRelease` drops all of it.
@MainActor final class AudioSurfaceSession: ObservableObject {
    static let rates: [Float] = [0.75, 1, 1.25, 1.5, 2]
    static let skipSeconds = 10.0
    nonisolated static let maxSeconds = 3600.0
    enum Phase: Equatable { case loading, ready, failed }
    typealias Load = @Sendable (URL, DisplayURLPolicy) async throws -> Data

    typealias PreparePlayback = @Sendable (Data) async throws -> PreparedAudioPlayback

    typealias DecodeWaveform = @Sendable (Data, String) async throws -> [Float]

    let audio: DisplayAudio
    @Published private(set) var phase = Phase.loading
    @Published private(set) var time = 0.0
    @Published private(set) var duration = 0.0
    @Published private(set) var playing = false
    @Published private(set) var rate: Float = 1
    @Published private(set) var peaks: [Float] = []
    /// A highlight the caller asked for; without one it follows the playback position.
    @Published private(set) var pinnedSpan: Int?
    private(set) var released = false
    private(set) var player: AVAudioPlayer?
    private(set) var loading: Task<Void, Never>?
    private(set) var waveformLoading: Task<Void, Never>?
    private var ticker: Task<Void, Never>?
    private var pendingSeek: Double?
    private let policy: DisplayURLPolicy
    private let load: Load
    private let decodeWaveform: DecodeWaveform
    private let preparePlayback: PreparePlayback

    init(audio: DisplayAudio, policy: DisplayURLPolicy,
         load: @escaping Load = { try await ImageSurfaceLoader.load($0, policy: $1) },
         decodeWaveform: @escaping DecodeWaveform = { await AudioWaveform.peaks(data: $0, pathExtension: $1) },
         preparePlayback: @escaping PreparePlayback = { try PreparedAudioPlayback(data: $0) }) {
        self.audio = audio
        self.policy = policy
        self.load = load
        self.decodeWaveform = decodeWaveform
        self.preparePlayback = preparePlayback
        start()
    }

    var activeSpan: Int? { pinnedSpan ?? audio.activeSpan(at: time) }

    private func start() {
        // A previously admitted local path may now resolve through an out-of-folder symlink.
        guard policy.allowsNavigation(to: audio.url) else { return fail() }
        phase = .loading
        let url = audio.url, policy = policy, load = load, prepare = preparePlayback
        loading = Task { [weak self] in
            do {
                let data = try await load(url, policy)
                try Task.checkCancellation()
                // AVFoundation's synchronous construction/preparation has no interrupt API.
                // Do not retain the session while it runs. Forward cancellation to cooperative
                // preparers, and discard their result if they complete after close.
                let worker = Task.detached(priority: .userInitiated) {
                    try Task.checkCancellation()
                    return try await prepare(data)
                }
                let prepared = try await withTaskCancellationHandler {
                    try await worker.value
                } onCancel: { worker.cancel() }
                try Task.checkCancellation()
                self?.finish(prepared, data: data)
            } catch {
                self?.fail()
            }
        }
    }

    private func finish(_ prepared: PreparedAudioPlayback, data: Data) {
        guard !released, let player = prepared.takePlayer() else { return }
        player.rate = rate
        self.player = player
        duration = player.duration
        phase = .ready
        if let pendingSeek { move(to: pendingSeek) }
        pendingSeek = nil
        // Optional drawing must neither delay controls nor scan samples on the main actor.
        // Keep a separate cancellation handle; a decoder that ignores it is release-fenced too.
        let decodeWaveform = decodeWaveform, pathExtension = audio.url.pathExtension
        waveformLoading = Task.detached(priority: .utility) { [weak self] in
            let peaks = (try? await decodeWaveform(data, pathExtension)) ?? []
            guard !Task.isCancelled else { return }
            await self?.publishWaveform(peaks)
        }
    }

    private func publishWaveform(_ peaks: [Float]) {
        guard !released, phase == .ready else { return }
        self.peaks = peaks
    }

    private func fail() {
        guard !released else { return }
        phase = .failed
    }

    func retry() {
        guard !released, phase == .failed else { return }
        start()
    }

    /// Keeps play/pause as it is. A seek made while loading applies once the audio is there.
    @discardableResult
    func seek(to seconds: Double, span: Int? = nil) -> Bool {
        guard !released, phase != .failed, seconds.isFinite else { return false }
        pinnedSpan = span
        if phase == .loading { pendingSeek = seconds } else { move(to: seconds) }
        return true
    }

    private func move(to seconds: Double) {
        // At exactly the end `AVAudioPlayer` starts over, so stop just short of it.
        let target = min(max(seconds, 0), max(0, duration - 0.01))
        player?.currentTime = target
        time = target
    }

    func skip(_ seconds: Double) { seek(to: time + seconds) }

    func setRate(_ value: Float) {
        guard !released, Self.rates.contains(value) else { return }
        rate = value
        player?.rate = value
    }

    func togglePlay() {
        guard !released, let player else { return }
        pinnedSpan = nil
        ticker?.cancel()
        if playing {
            player.pause()
            playing = false
            time = player.currentTime
            return
        }
        playing = player.play()
        guard playing else { return }
        ticker = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(50))
                guard !Task.isCancelled, let self, let player = self.player else { return }
                self.time = player.currentTime
                if !player.isPlaying { self.playing = false; return }
            }
        }
    }

    func stopAndRelease() {
        guard !released else { return }
        released = true
        loading?.cancel(); loading = nil
        waveformLoading?.cancel(); waveformLoading = nil
        ticker?.cancel(); ticker = nil
        player?.stop(); player = nil
        playing = false
        peaks = []
    }
}

enum AudioWaveform {
    static let buckets = 240

    /// Loudest sample of each slice, scaled so that the loudest slice is 1. Empty when the file
    /// cannot be decoded for drawing; playback does not depend on it.
    nonisolated static func peaks(data: Data, pathExtension: String) async -> [Float] {
        // `AVAudioFile` reads only files. The copy is private to this user and removed at once.
        let folder = FileManager.default.temporaryDirectory
            .appendingPathComponent("softmax-audio-\(UUID().uuidString)", isDirectory: true)
        guard (try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false,
            attributes: [.posixPermissions: 0o700])) != nil else { return [] }
        defer { try? FileManager.default.removeItem(at: folder) }
        let copy = folder.appendingPathComponent("clip").appendingPathExtension(pathExtension)
        guard (try? data.write(to: copy)) != nil, let file = try? AVAudioFile(forReading: copy),
              file.length > 0, file.processingFormat.sampleRate > 0,
              Double(file.length) / file.processingFormat.sampleRate <= AudioSurfaceSession.maxSeconds,
              let buffer = AVAudioPCMBuffer(pcmFormat: file.processingFormat, frameCapacity: 32_768) else { return [] }
        let length = Int(file.length)
        var peaks = [Float](repeating: 0, count: min(buckets, length))
        var position = 0
        while !Task.isCancelled, file.framePosition < file.length {
            guard (try? file.read(into: buffer)) != nil, buffer.frameLength > 0,
                  let channels = buffer.floatChannelData else { break }
            for channel in 0..<Int(buffer.format.channelCount) {
                for frame in 0..<Int(buffer.frameLength) {
                    let bucket = min(peaks.count - 1, (position + frame) * peaks.count / length)
                    peaks[bucket] = max(peaks[bucket], abs(channels[channel][frame]))
                }
            }
            position += Int(buffer.frameLength)
        }
        let loudest = peaks.max() ?? 0
        return loudest > 0 ? peaks.map { $0 / loudest } : peaks
    }
}

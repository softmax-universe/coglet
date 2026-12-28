import Foundation
import FaceMac

/// Provider PCM waiting for the shared sink, not a second native playback queue.
/// Only capacity is retryable. The caller drives `drain` from its playback clock.
@MainActor public final class RealtimeSpeechQueue {
    private let speech: FaceSpeechSink
    private let begin: () -> UUID
    private var token: UUID?
    private var frames: [PCMFrame] = []
    private var samples = 0
    private var seconds = 0.0
    private var rate: Double?
    private var ended = false
    public var active: Bool { token != nil }
    public var pendingCount: Int { frames.count }
    // Bound unheard provider storage independently of the sink's 10 s / 512 entries.
    public static let maximumPendingSeconds = 30.0
    public static let maximumPendingSamples = 1_920_000
    public static let maximumPendingFrames = 8192

    public init(speech: FaceSpeechSink, begin: @escaping () -> UUID) {
        self.speech = speech; self.begin = begin
    }
    public func enqueue(_ incoming: [PCMFrame]) throws {
        do {
            guard !ended else { throw FacePlaybackError.stale }
            for frame in incoming {
                guard frame.sampleRate.isFinite, (8000...192000).contains(frame.sampleRate),
                      !frame.samples.isEmpty, frame.samples.allSatisfy({ $0.isFinite && abs($0) <= 1 }),
                      rate == nil || rate == frame.sampleRate else { throw FacePlaybackError.invalidPCM }
                // A frame larger than the sink's per-frame limit can never drain.
                guard frame.samples.count <= Int(frame.sampleRate) else { throw FacePlaybackError.capacity }
                if token == nil { token = begin() }
                rate = frame.sampleRate
                try drain()
                if frames.isEmpty, let token {
                    do { try speech.enqueue(frame, token: token); continue }
                    catch FacePlaybackError.capacity { /* retain this exact frame below */ }
                }
                let duration = Double(frame.samples.count) / frame.sampleRate
                guard frames.count < Self.maximumPendingFrames,
                      frame.samples.count <= Self.maximumPendingSamples - samples,
                      seconds + duration <= Self.maximumPendingSeconds else { throw FacePlaybackError.capacity }
                frames.append(frame); samples += frame.samples.count; seconds += duration
            }
        } catch { cancel(); throw error }
    }
    public func finish() throws {
        guard token != nil else { return }
        ended = true
        try drain()
    }
    public func drain() throws {
        guard let current = token else { return }
        do {
            // Output replacement flushes native audio, but does not cancel pending provider PCM.
            // Keep ownership even after provider end, until this tail is scheduled.
            if current == speech.lostToken { token = begin() }
            guard let token else { return }
            speech.tick()
            while let frame = frames.first {
                do { try speech.enqueue(frame, token: token) }
                catch FacePlaybackError.capacity { return }
                frames.removeFirst(); samples -= frame.samples.count
                seconds = frames.isEmpty ? 0 : max(0, seconds - Double(frame.samples.count) / frame.sampleRate)
            }
            if ended { try speech.finish(token: token) }
        } catch { cancel(); throw error }
    }
    /// Returns false for an output change: it is not the end of the provider reply.
    public func playbackEnded(cancelled: Bool) -> Bool {
        if cancelled, let token, token == speech.lostToken { return false }
        reset()
        return true
    }
    public func cancel() {
        reset() // Fence pending audio before stop can synchronously call playbackEnded.
        speech.stop()
    }
    private func reset() {
        token = nil; frames.removeAll(); samples = 0; seconds = 0; rate = nil; ended = false
    }
}

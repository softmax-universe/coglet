import Foundation
import Speech
import AVFoundation
import SoftmaxCore
import FaceMac

/// Explicit speech permission, on-device only. Never silently uploads PCM.
@MainActor final class LocalSpeechInput {
    private var recognition: SFSpeechRecognitionTask?
    private var revision = UUID()
    private var pending: CheckedContinuation<String, any Error>?
    private var timeout: Task<Void, Never>?
    private var transcribeAccumulator = SpeechSegmentAccumulator()
    private let names: @MainActor () -> [String]
    /// `names` is read at each utterance and only given to the recognizer on this Mac.
    init(names: @escaping @MainActor () -> [String] = { [] }) { self.names = names }
    enum Failure: LocalizedError, Equatable {
        case unavailable, permissionDenied
        var errorDescription: String? {
            switch self {
            case .unavailable: "On-device speech recognition unavailable. No audio was uploaded."
            case .permissionDenied: "Speech Recognition is not allowed. No audio was uploaded."
            }
        }
    }
    /// The person's language if this Mac can recognize it locally; nil keeps the process's default
    /// locale. Their own region comes first: the cloud list narrows `en-AU` to `en-US`.
    static func recognitionLanguage(
        _ languages: [String] = Locale.preferredLanguages,
        onDevice: (String) -> Bool = { SFSpeechRecognizer(locale: Locale(identifier: $0))?.supportsOnDeviceRecognition == true }
    ) -> String? {
        [languages.first, VoiceLanguage.preferred(languages)?.tag].compactMap { $0 }.first(where: onDevice)
    }
    /// Reading status never prompts. Settings offers recovery only for a denied permission.
    static func authorizationStatus() -> SFSpeechRecognizerAuthorizationStatus {
        SFSpeechRecognizer.authorizationStatus()
    }
    /// The recognizer for a turn, and for asking whether this Mac has local speech at all.
    static func recognizer() -> SFSpeechRecognizer? {
        guard let language = recognitionLanguage() else { return SFSpeechRecognizer() }
        return SFSpeechRecognizer(locale: Locale(identifier: language))
    }
    /// Silence ends recognition with an error, not an empty result: that one is an empty transcript.
    nonisolated static func outcome(of error: any Error) -> Result<String, any Error> {
        let error = error as NSError
        // 1110 is "No speech detected".
        if error.domain == "kAFAssistantErrorDomain", error.code == 1110 { return .success("") }
        return .failure(Failure.unavailable)
    }
    private var streamRequest: SFSpeechAudioBufferRecognitionRequest?
    private var streamTask: SFSpeechRecognitionTask?
    private var streamID: UUID?
    private var streamTimeout: Task<Void, Never>?
    /// Kept for as long as its task, which is not known to retain it.
    private var streamRecognizer: SFSpeechRecognizer?

    /// Words to show while the key is held; `transcribe` of the whole capture stays authoritative.
    /// Never prompts: without an earlier grant there are no partials.
    @discardableResult
    func startStreaming(
        hints: [String]? = nil,
        onPartial: @escaping @MainActor (String) -> Void,
        onFinal: (@MainActor (String) -> Void)? = nil
    ) -> Bool {
        finishStreaming()
        guard Self.authorizationStatus() == .authorized,
              let recognizer = Self.recognizer(), recognizer.supportsOnDeviceRecognition else { return false }
        let id = UUID(); streamID = id
        let request = SFSpeechAudioBufferRecognitionRequest()
        request.requiresOnDeviceRecognition = true
        request.shouldReportPartialResults = true
        let bounded = SpeechHints.bounded(hints ?? names())
        if !bounded.isEmpty { request.contextualStrings = bounded }
        streamRequest = request; streamRecognizer = recognizer
        streamTask = recognizer.recognitionTask(with: request) { @Sendable [weak self] result, error in
            let final = result?.isFinal == true
            let text = result?.bestTranscription.formattedString
            let hasError = error != nil
            Task { @MainActor in
                guard self?.streamID == id else { return }
                if hasError {
                    self?.finishStreaming()
                    return
                }
                if let text { onPartial(text) }
                if final {
                    self?.finishStreaming()
                    if let text { onFinal?(text) }
                }
            }
        }
        return true
    }
    func append(_ frame: PCMFrame) {
        guard let streamRequest, let buffer = Self.buffer(frame) else { return }
        streamRequest.append(buffer)
    }
    /// Graceful key-up: signal end of audio so the recognizer flushes trailing words before closing.
    func endStreaming(grace: Duration = .seconds(2)) {
        guard let id = streamID else { return }
        streamRequest?.endAudio(); streamRequest = nil
        streamTimeout?.cancel()
        streamTimeout = Task { [weak self] in
            do { try await Task.sleep(for: grace) } catch { return }
            guard self?.streamID == id else { return }
            self?.finishStreaming()
        }
    }
    /// Immediate cancel/teardown: later partials are fenced.
    func finishStreaming() {
        streamTimeout?.cancel(); streamTimeout = nil
        streamID = nil
        streamRequest?.endAudio(); streamRequest = nil
        streamTask?.cancel(); streamTask = nil; streamRecognizer = nil
    }
    private static func buffer(_ frame: PCMFrame) -> AVAudioPCMBuffer? {
        guard let format = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: frame.sampleRate, channels: 1, interleaved: false),
              let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(frame.samples.count)),
              let channel = buffer.floatChannelData?[0] else { return nil }
        buffer.frameLength = AVAudioFrameCount(frame.samples.count)
        frame.samples.withUnsafeBufferPointer { samples in
            if let base = samples.baseAddress { channel.update(from: base, count: samples.count) }
        }
        return buffer
    }
    func transcribe(_ utterance: Utterance) async throws -> String {
        let current = UUID(); revision = current
        let status = await withCheckedContinuation { continuation in
            // Speech/TCC may invoke this legacy ObjC block off the main actor.
            SFSpeechRecognizer.requestAuthorization { @Sendable status in
                continuation.resume(returning: status)
            }
        }
        guard revision == current else { throw Failure.unavailable }
        if status == .denied || status == .restricted { throw Failure.permissionDenied }
        guard status == .authorized, let recognizer = Self.recognizer(), recognizer.supportsOnDeviceRecognition else { throw Failure.unavailable }
        let request = SFSpeechAudioBufferRecognitionRequest()
        request.requiresOnDeviceRecognition = true
        // Observe partials so pause-boundary resets in SFSpeechRecognizer do not discard earlier segments.
        request.shouldReportPartialResults = true
        let hints = SpeechHints.bounded(names())
        if !hints.isEmpty { request.contextualStrings = hints }
        for frame in utterance.frames {
            guard let buffer = Self.buffer(frame) else { throw Failure.unavailable }
            request.append(buffer)
        }
        request.endAudio()
        transcribeAccumulator.reset()
        return try await withCheckedThrowingContinuation { continuation in
            pending = continuation
            // Snapshot non-Sendable Speech objects here, then cross to MainActor.
            // The block itself must not inherit MainActor from transcribe().
            recognition = recognizer.recognitionTask(with: request) { @Sendable [weak self] result, error in
                let final = result?.isFinal == true
                let text = result?.bestTranscription.formattedString
                let failure = error.map { LocalSpeechInput.outcome(of: $0) }
                Task { @MainActor in
                    guard let self, self.revision == current else { return }
                    if let text { self.transcribeAccumulator.update(text) }
                    if final {
                        let combined = self.transcribeAccumulator.text
                        self.finish(.success(combined.isEmpty ? (text ?? "") : combined))
                    } else if let failure {
                        let combined = self.transcribeAccumulator.text
                        if !combined.isEmpty, case .success("") = failure {
                            self.finish(.success(combined))
                        } else {
                            self.finish(failure)
                        }
                    }
                }
            }
            timeout = Task { [weak self] in
                try? await Task.sleep(for: .seconds(30))
                guard !Task.isCancelled else { return }
                self?.finish(.failure(Failure.unavailable))
            }
        }
    }
    public func cancel() { finishStreaming(); revision = UUID(); finish(.failure(Failure.unavailable)) }
    private func finish(_ result: Result<String, any Error>) {
        transcribeAccumulator.reset()
        guard let pending else { return }; self.pending = nil
        timeout?.cancel(); timeout = nil; recognition?.cancel(); recognition = nil
        pending.resume(with: result)
    }
}

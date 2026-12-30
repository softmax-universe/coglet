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
    private var streamResult: Result<String, any Error>?
    private var streamWaiter: CheckedContinuation<String, any Error>?
    private var streamTimeout: Task<Void, Never>?

    /// Does not prompt at key-down. A first-use authorization still goes through transcribe.
    @discardableResult
    func startStreaming(hints: [String]? = nil, onPartial: @escaping @MainActor (String) -> Void) -> Bool {
        cancelStream()
        guard Self.authorizationStatus() == .authorized,
              let recognizer = Self.recognizer(), recognizer.supportsOnDeviceRecognition else { return false }
        let id = UUID(); streamID = id
        let request = SFSpeechAudioBufferRecognitionRequest()
        request.requiresOnDeviceRecognition = true
        request.shouldReportPartialResults = true
        request.contextualStrings = SpeechHints.bounded(hints ?? names())
        streamRequest = request
        streamTask = recognizer.recognitionTask(with: request) { @Sendable [weak self] result, error in
            let text = result?.bestTranscription.formattedString
            let final = result?.isFinal == true
            let failure = error.map { LocalSpeechInput.outcome(of: $0) }
            Task { @MainActor in
                guard let self, streamID == id, streamResult == nil else { return }
                if let text { onPartial(text) }
                if final, let text { resolveStream(.success(text)) }
                else if let failure { resolveStream(failure) }
            }
        }
        return true
    }
    func append(_ frame: PCMFrame) {
        guard let request = streamRequest, streamResult == nil,
              let format = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: frame.sampleRate, channels: 1, interleaved: false),
              let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(frame.samples.count)),
              let channel = buffer.floatChannelData?[0] else { return }
        buffer.frameLength = AVAudioFrameCount(frame.samples.count)
        frame.samples.withUnsafeBufferPointer { samples in
            if let base = samples.baseAddress { channel.update(from: base, count: samples.count) }
        }
        request.append(buffer)
    }
    func finishStreaming() {
        guard streamID != nil else { return }
        streamRequest?.endAudio(); streamRequest = nil
        guard streamResult == nil, streamTimeout == nil else { return }
        streamTimeout = Task { [weak self] in
            do { try await Task.sleep(for: .seconds(6)) } catch { return }
            self?.resolveStream(.failure(Failure.unavailable))
        }
    }
    private func resolveStream(_ result: Result<String, any Error>) {
        guard streamID != nil, streamResult == nil else { return }
        streamResult = result
        streamTimeout?.cancel(); streamTimeout = nil
        streamTask?.cancel(); streamTask = nil; streamRequest = nil
        let waiter = streamWaiter; streamWaiter = nil
        waiter?.resume(with: result)
    }
    private func cancelStream() {
        resolveStream(.failure(Failure.unavailable))
        streamID = nil; streamResult = nil
    }
    func transcribe(_ utterance: Utterance) async throws -> String {
        if streamID != nil {
            finishStreaming()
            if let streamResult { return try streamResult.get() }
            return try await withCheckedThrowingContinuation { streamWaiter = $0 }
        }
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
        request.shouldReportPartialResults = false
        let hints = SpeechHints.bounded(names())
        if !hints.isEmpty { request.contextualStrings = hints }
        for frame in utterance.frames {
            guard let format = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: frame.sampleRate, channels: 1, interleaved: false),
                  let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(frame.samples.count)),
                  let channel = buffer.floatChannelData?[0] else { throw Failure.unavailable }
            buffer.frameLength = AVAudioFrameCount(frame.samples.count)
            frame.samples.withUnsafeBufferPointer { samples in
                if let base = samples.baseAddress { channel.update(from: base, count: samples.count) }
            }
            request.append(buffer)
        }
        request.endAudio()
        return try await withCheckedThrowingContinuation { continuation in
            pending = continuation
            // Snapshot non-Sendable Speech objects here, then cross to MainActor.
            // The block itself must not inherit MainActor from transcribe().
            recognition = recognizer.recognitionTask(with: request) { @Sendable [weak self] result, error in
                let final = result?.isFinal == true
                let text = result?.bestTranscription.formattedString
                let failure = error.map { LocalSpeechInput.outcome(of: $0) }
                Task { @MainActor in
                    guard self?.revision == current else { return }
                    if final, let text { self?.finish(.success(text)) }
                    else if let failure { self?.finish(failure) }
                }
            }
            timeout = Task { [weak self] in
                try? await Task.sleep(for: .seconds(30))
                guard !Task.isCancelled else { return }
                self?.finish(.failure(Failure.unavailable))
            }
        }
    }
    public func cancel() { cancelStream(); revision = UUID(); finish(.failure(Failure.unavailable)) }
    private func finish(_ result: Result<String, any Error>) {
        guard let pending else { return }; self.pending = nil
        timeout?.cancel(); timeout = nil; recognition?.cancel(); recognition = nil
        pending.resume(with: result)
    }
}

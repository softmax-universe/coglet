import Foundation
import FaceMac

public enum ConversationSource: String, Sendable { case voice, text }
public enum HubConversationEvent: Sendable {
    case speech(turn: String, text: String, chunk: UInt64, final: Bool)
    case audio(turn: String, frames: [PCMFrame], chunk: UInt64, seq: UInt64, finalAudio: Bool, final: Bool)
    case turnDone(turn: String)
    case mood(turn: String, name: String, intensity: Int, durationMS: Int)
    case failed(turn: String)
}
@MainActor public protocol ConversationHubLink: HubLink {
    var conversationSupported: Bool { get }
    var onConversation: ((HubConversationEvent) -> Void)? { get set }
    func conversationTurn(text: String, turnID: String, source: ConversationSource) throws
    func conversationCancel(turnID: String) throws
}

/// Correlates output with the current explicit turn; disconnect/cancel retire it
/// before stopping playback, so delayed synthesis/native callbacks cannot revive it.
@MainActor public final class HubConversationPlayback {
    private let speech: RuntimeSpeechPlayback
    private let driver: any FaceDriver
    public private(set) var turn: String?
    private var next: UInt64 = 0
    private var final = false
    private var openAudioChunk: UInt64?
    private var expectedSeq: UInt64 = 0
    public var onFailure: (() -> Void)?
    public init(speech: RuntimeSpeechPlayback, driver: any FaceDriver) {
        self.speech = speech; self.driver = driver
    }
    public func begin(_ id: String) { stop(); turn = id; next = 0; final = false }
    public func stop() { turn = nil; openAudioChunk = nil; expectedSeq = 0; final = false; speech.stop(); driver.reset() }
    public func receive(_ event: HubConversationEvent) {
        switch event {
        case .speech(let id, let text, let chunk, let end):
            guard id == turn else { return }
            guard !final, openAudioChunk == nil, chunk == next, chunk < 64, !text.isEmpty, text.utf8.count <= 4096 else { fail(); return }
            next += 1; final = end
            speech.enqueue(text: text, stream: id, chunk: chunk, final: end, completion: completion(for: id))
        case .audio(let id, let frames, let chunk, let seq, let finalAudio, let end):
            guard id == turn else { return }
            guard !final, (!end || finalAudio), chunk < 64, seq < 4096,
                  seq == expectedSeq, seq == 0 ? (openAudioChunk == nil && chunk == next) : openAudioChunk == chunk else { fail(); return }
            if seq == 0 { openAudioChunk = chunk }
            expectedSeq += 1
            if finalAudio { openAudioChunk = nil; expectedSeq = 0; next += 1; final = end }
            speech.enqueueAudio(frames: frames, stream: id, chunk: chunk, seq: seq,
                                finalAudio: finalAudio, final: end, completion: completion(for: id))
        case .turnDone(let id):
            guard id == turn else { return }
            guard openAudioChunk == nil, next > 0 else { fail(); return }
            final = true; speech.closeStream(id)
        case .mood(let id, let name, let intensity, let duration):
            guard id == turn else { return }
            do { try driver.setExpression(name, intensity: intensity, durationMS: duration) }
            catch { fail() }
        case .failed(let id): if id == turn { fail() }
        }
    }
    private func completion(for id: String) -> (String?) -> Void {
        { [weak self] error in
            guard let self, self.turn == id else { return }
            if error != nil { self.fail() }
        }
    }
    private func fail() { stop(); onFailure?() }
}
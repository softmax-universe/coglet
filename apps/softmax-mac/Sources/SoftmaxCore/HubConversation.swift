import Foundation
import FaceMac

public enum ConversationSource: String, Sendable { case voice, text }
public struct HubPresenceBadge: Equatable, Sendable {
    public let symbol: String
    public let label: String
    public init(symbol: String, label: String) { self.symbol = symbol; self.label = label }
}
public struct HubUnreadUpdate: Equatable, Identifiable, Sendable {
    public let id: String
    public let text: String
    public init(id: String, text: String) { self.id = id; self.text = text }
}
public struct HubPendingDomainUpdate: Equatable, Sendable {
    public let domain: String
    public let badge: HubPresenceBadge
    public let count: Int
    /// Conversation v6: newest first, possibly fewer than `count`. Empty from an older router.
    public let items: [HubUnreadUpdate]
    public init(domain: String, badge: HubPresenceBadge, count: Int, items: [HubUnreadUpdate] = []) {
        self.domain = domain; self.badge = badge; self.count = count; self.items = items
    }
}
public enum HubConversationEvent: Sendable {
    case placePresence(places: [HubPlace], pendingUpdates: [HubPendingDomainUpdate])
    case presenceUpdate(revision: UInt64, activeApp: String, badge: HubPresenceBadge?, pendingUpdates: [HubPendingDomainUpdate] = [])
    case speech(turn: String, text: String, chunk: UInt64, final: Bool)
    /// Conversation v5: the words of an audio chunk, sent before its first frame.
    case caption(turn: String, text: String, chunk: UInt64)
    /// Conversation v2: streamed 24 kHz mono PCM for one speech chunk (`seq` is contiguous from 0).
    case audio(turn: String, chunk: UInt64, seq: UInt64, frames: [PCMFrame], finalAudio: Bool, final: Bool)
    case turnDone(turn: String)
    case mood(turn: String, name: String, intensity: Int, durationMS: Int)
    case failed(turn: String)
}
@MainActor public protocol ConversationHubLink: HubLink {
    var conversationSupported: Bool { get }
    var delegatesLiveVoiceToFace: Bool { get }
    var conversationImagesSupported: Bool { get }
    func conversationImageTurn(text: String, turnID: String, image: ConversationImage) throws
    var domainUpdatesSupported: Bool { get }
    var onConversation: ((HubConversationEvent) -> Void)? { get set }
    func conversationTurn(text: String, turnID: String, source: ConversationSource) throws
    func conversationCancel(turnID: String) throws
    func foregroundChanged(_ snapshot: ForegroundSnapshot) throws
    func conversationTurn(text: String, turnID: String, source: ConversationSource, focusSeq: UInt64?) throws
    func consumeDomainUpdates(domain: String, turnID: String) throws
    /// Conversation v6: drop unread updates the user closed, without a reply.
    func dismissDomainUpdates(domain: String, ids: [String]) throws
    /// Whether replies should arrive as audio; a v5 router sends text alone otherwise.
    func replyModeChanged(audio: Bool) throws
}
public extension ConversationHubLink {
    var delegatesLiveVoiceToFace: Bool { false }
    var conversationImagesSupported: Bool { false }
    func conversationImageTurn(text: String, turnID: String, image: ConversationImage) throws { throw HubError.unavailable }
    var domainUpdatesSupported: Bool { false }
    func foregroundChanged(_ snapshot: ForegroundSnapshot) throws {}
    func replyModeChanged(audio: Bool) throws {}
    func conversationTurn(text: String, turnID: String, source: ConversationSource, focusSeq: UInt64?) throws {
        try conversationTurn(text: text, turnID: turnID, source: source)
    }
    func consumeDomainUpdates(domain: String, turnID: String) throws {
        throw HubError.unavailable
    }
    func dismissDomainUpdates(domain: String, ids: [String]) throws { throw HubError.unavailable }
}
public struct ForegroundSnapshot: Equatable, Sendable {
    public let seq: UInt64
    public let appBundleID: String
    public let appName: String
    public let executableName: String
    public init(seq: UInt64, appBundleID: String, appName: String, executableName: String) {
        self.seq = seq; self.appBundleID = appBundleID; self.appName = appName; self.executableName = executableName
    }
}

/// Correlates output with the current turn (user-initiated or hub-initiated "proactive");
/// disconnect/cancel retire it before stopping playback, so delayed synthesis/native
/// callbacks cannot revive it. `turn` returns to nil after every completed turn.
@MainActor public final class HubConversationPlayback {
    private let speech: RuntimeSpeechPlayback
    private let driver: any FaceDriver
    public private(set) var turn: String? { didSet { if turn != oldValue { onTurnChanged?() } } }
    /// Runs in the middle of a turn change: read `turn`, but don't change it.
    public var onTurnChanged: (() -> Void)?
    /// The turn begun here has had no words or audio yet. A turn the router starts never waits.
    public private(set) var awaitingReply = false { didSet { if awaitingReply != oldValue { onAwaitingReplyChanged?() } } }
    /// Like `onTurnChanged`, may run in the middle of a turn change: read, but don't change anything here.
    public var onAwaitingReplyChanged: (() -> Void)?
    /// The turn has had words or audio and its end has not arrived, so the router may still be working.
    public var replyUnfinished: Bool { turn != nil && !final && (next > 0 || !worded.isEmpty) }
    /// More words or audio arrived, or the reply ended. Read only, as in `onTurnChanged`.
    public var onReplyProgress: (() -> Void)?
    private var next: UInt64 = 0
    private var final = false
    private var openAudioChunk: UInt64?
    private var expectedSeq: UInt64 = 0
    private var retiredTurns: [String] = []
    /// Decided once per turn, at its first output: playback needs contiguous chunks, so a turn
    /// that starts silent stays silent and a spoken one stays spoken unless it is silenced.
    private var silent: Bool?
    private var worded: Set<UInt64> = []
    public var speaks: () -> Bool = { true }
    public var onText: ((_ turn: String, _ text: String, _ chunk: UInt64) -> Void)?
    /// A silent or silenced turn got audio whose words the router never sent (conversation v4 and older).
    public var onAudioOnly: ((String) -> Void)?
    public var onFailure: (() -> Void)?
    /// First words, first audio and playback end of a turn; may repeat.
    public var onMilestone: ((_ turn: String, _ milestone: TurnTimingRecorder.Milestone) -> Void)?
    /// Whether a hub-initiated turn may start now (idle, not onboarding/listening/speaking).
    public var allowProactive: (() -> Bool)?
    public var onProactiveRejected: ((String) -> Void)?
    public var onProactiveBegin: (() -> Void)?
    public init(speech: RuntimeSpeechPlayback, driver: any FaceDriver) {
        self.speech = speech; self.driver = driver
        speech.onStreamStarted = { [weak self] stream in self?.onMilestone?(stream, .firstAudio) }
        speech.onStreamDrained = { [weak self] stream in
            guard let self, self.turn == stream, self.final else { return }
            self.onMilestone?(stream, .playbackEnd)
            self.retireCurrentTurn()
        }
    }
    public func begin(_ id: String) { stop(); turn = id; resetTurn(); awaitingReply = true }
    public func stop() {
        if let turn { retire(turn) }
        turn = nil; resetTurn(); speech.stop(); driver.reset()
        onReplyProgress?()
    }
    private func resetTurn() {
        next = 0; final = false; openAudioChunk = nil; expectedSeq = 0; silent = nil; worded = []; awaitingReply = false
    }
    /// Stops this turn's speech and keeps receiving its words.
    public func silenceCurrentTurn() {
        guard turn != nil, silent != true else { return }
        silent = true
        speech.stop()
        if let turn, next > 0, !worded.contains(next - 1) { onAudioOnly?(turn) }
        if final { retireCurrentTurn() }
    }
    private func isSilent() -> Bool {
        if let silent { return silent }
        let decided = !speaks()
        silent = decided
        return decided
    }
    private func words(_ text: String, chunk: UInt64, turn id: String) {
        awaitingReply = false
        worded.insert(chunk); onText?(id, text, chunk)
        onMilestone?(id, .firstWords)
        onReplyProgress?()
    }
    private func retire(_ id: String) {
        guard !retiredTurns.contains(id) else { return }
        if retiredTurns.count == 16 { retiredTurns.removeFirst() }
        retiredTurns.append(id)
    }
    private func retireCurrentTurn() {
        if let turn { retire(turn) }
        turn = nil; resetTurn()
        onReplyProgress?()
    }
    /// A frame for another id may only open a proactive turn, and only when idle.
    private func admit(_ id: String, opening: Bool) -> Bool {
        if id == turn { return true }
        guard opening, !retiredTurns.contains(id) else { return false }
        // The network turn can finish seconds before playback drains: `turn` stays set until then.
        if turn != nil || allowProactive?() == false {
            retire(id); onProactiveRejected?(id); return false
        }
        turn = id; resetTurn()
        onProactiveBegin?()
        return true
    }
    public func receive(_ event: HubConversationEvent) {
        switch event {
        case .presenceUpdate, .placePresence: return
        case .speech(let id, let text, let chunk, let end):
            guard admit(id, opening: chunk == 0) else { return }
            guard !final, openAudioChunk == nil, chunk == next, chunk < 64, !text.isEmpty, text.utf8.count <= 4096 else { fail(); return }
            next += 1; final = end
            words(text, chunk: chunk, turn: id)
            guard !isSilent() else { if end { retireCurrentTurn() }; return }
            speech.enqueue(text: text, stream: id, chunk: chunk, final: end) { [weak self] error in
                guard let self, self.turn == id, self.silent != true, error != nil else { return }
                self.fail()
            }
        case .caption(let id, let text, let chunk):
            guard admit(id, opening: chunk == 0) else { return }
            guard chunk < 64, !text.isEmpty, text.utf8.count <= 4096 else { fail(); return }
            words(text, chunk: chunk, turn: id)
        case .audio(let id, let chunk, let seq, let frames, let finalAudio, let end):
            guard admit(id, opening: chunk == 0 && seq == 0) else { return }
            if seq == 0 {
                guard !final, openAudioChunk == nil, chunk == next, chunk < 64 else { fail(); return }
                next += 1; openAudioChunk = chunk; expectedSeq = 1
            } else {
                guard openAudioChunk == chunk, seq == expectedSeq else { fail(); return }
                expectedSeq += 1
            }
            awaitingReply = false
            if finalAudio { openAudioChunk = nil }
            if end { final = true }
            onReplyProgress?()
            guard !isSilent() else {
                if seq == 0, !worded.contains(chunk) { onAudioOnly?(id) }
                if end { retireCurrentTurn() }
                return
            }
            speech.enqueueAudio(stream: id, chunk: chunk, seq: seq, frames: frames, finalAudio: finalAudio, final: end) { [weak self] error in
                guard let self, self.turn == id, self.silent != true, error != nil else { return }
                self.fail()
            }
        case .mood(let id, let name, let intensity, let duration):
            guard admit(id, opening: true) else { return }
            // A mood is decoration: an unknown name shows a near face, and nothing about it ends the reply.
            try? driver.setExpression(FaceExpression.nearest(name).rawValue, intensity: intensity, durationMS: duration)
        case .turnDone(let id):
            guard id == turn else { return }
            if next == 0 || silent == true { speech.closeStream(id); retireCurrentTurn(); return }
            final = true
            onReplyProgress?()
            speech.closeStream(id) // may drain immediately -> onStreamDrained
        case .failed(let id): if id == turn { fail() }
        }
    }
    private func fail() { stop(); onFailure?() }
}

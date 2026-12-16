import Foundation

// feature: face.reactions
/// Local face triggers for a client's own voice session (design §5, "the iPhone and Mac drive their own voice turns
/// locally"): wake/engage -> perk, a finished reply -> its reaction beat (`BearReactions`), long replies -> story
/// while spoken, a delegated job -> working, link down -> disconnected, tap -> poke. Hub beats from presence.watch
/// pass through, minus the copy of a beat this session just played itself.
///
/// `update` is idempotent: calling it again with the same input returns the same beat (same seq), so a view can
/// call it while computing its model.
public final class BearFaceCues {
    public struct Input {
        public var phase: BearVoicePhase
        /// The remote presence state for this session's face (hub `presence.watch`), if any.
        public var presence: String?
        public var mood: String?
        public var replyText: String?
        public var replyStarted: Date?
        public var replyFinal: Bool
        /// The latest hub beat for this face (only pass it while fresh: `beatAt` within ~2 s).
        public var remoteBeat: BearBeat?
        /// Text only is on: the bear is quiet (eating a popsicle) instead of listening.
        public var textOnly: Bool
        public init(phase: BearVoicePhase, presence: String? = nil, mood: String? = nil, replyText: String? = nil,
                    replyStarted: Date? = nil, replyFinal: Bool = false, remoteBeat: BearBeat? = nil, textOnly: Bool = false) {
            self.phase = phase; self.presence = presence; self.mood = mood; self.replyText = replyText
            self.replyStarted = replyStarted; self.replyFinal = replyFinal; self.remoteBeat = remoteBeat; self.textOnly = textOnly
        }
    }

    /// A hub beat this close after a local one of the same name is the same event (hub reply beats).
    public static let duplicateWindow = 3.0
    static let asleepish: Set<BearVoicePhase> = [.asleep, .connecting, .offline, .permission]
    static let awake: Set<BearVoicePhase> = [.listening, .holding]

    private var seq = 0
    private var lastPhase: BearVoicePhase?
    private var replyKey: Date?
    private var remoteSeq: Int?
    private var played: [String: Date] = [:]
    public private(set) var beat: BearBeat?

    public init() {}

    private func fire(_ name: String, now: Date) {
        seq += 1
        beat = BearBeat(name, seq: seq)
        played[name] = now
    }

    /// Tap on the face.
    public func poke(now: Date = Date()) { fire("poke", now: now) }

    /// The face state for `input` and the beat to play (a new seq means play it).
    public func update(_ input: Input, now: Date = Date()) -> (expression: String, beat: BearBeat?) {
        let phase = input.phase
        if lastPhase != phase {
            if Self.awake.contains(phase), lastPhase.map({ Self.asleepish.contains($0) || $0 == .listening && phase == .holding }) ?? true {
                fire("perk", now: now)
            }
            lastPhase = phase
        }
        if input.replyFinal, let started = input.replyStarted, started != replyKey, let text = input.replyText,
           !text.trimmingCharacters(in: .whitespaces).isEmpty {
            replyKey = started
            if let b = BearReactions.reply(text, mood: input.mood).beat { fire(b, now: now) }
        }
        if let remote = input.remoteBeat, remote.seq != remoteSeq {
            remoteSeq = remote.seq
            let mine = played[remote.name].map { now.timeIntervalSince($0) < Self.duplicateWindow } ?? false
            if !mine { fire(remote.name, now: now) }
        }
        return (Self.expression(input), beat)
    }

    /// The continuous state: the phase's face with the v2 states layered on.
    public static func expression(_ input: Input) -> String {
        let remote = input.presence
        switch input.phase {
        case .offline: return "disconnected"
        case .thinking: return remote == "working" ? "working" : "thinking"
        case .speaking:
            if remote == "story" || remote == "music" { return remote! }
            switch BearReactions.classify(input.replyText) {
            case "story": return "story"
            case "music": return "music"
            default: return "speaking"
            }
        case .listening where input.mood == nil && remote == "music": return "music"
        default: return input.phase.expression(mood: input.textOnly ? nil : input.mood, textOnly: input.textOnly)
        }
    }
}
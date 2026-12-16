import Foundation

/// Rendering vocabulary only; no Babybear session/transport ownership is ported.
public enum BearVoicePhase: String, CaseIterable {
    case connecting, offline, permission, asleep, listening, muted, thinking, speaking
    case notPlaying, interrupted, writing, holding

    public func expression(mood: String?, textOnly: Bool = false) -> String {
        if textOnly && [.listening, .holding, .writing, .interrupted, .muted].contains(self) { return "quiet" }
        switch self {
        case .asleep: return "sleeping"
        case .connecting, .offline, .permission, .notPlaying: return "oops"
        case .thinking: return "thinking"
        case .speaking: return "speaking"
        case .writing: return mood ?? "speaking"
        default: return mood ?? "listening"
        }
    }
}

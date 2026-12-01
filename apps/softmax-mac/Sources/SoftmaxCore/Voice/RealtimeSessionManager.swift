import Foundation

/// Active voice route, shown honestly in the menu bar and Audio settings.
public enum VoiceRoute: String, Equatable, Sendable {
    case openaiRealtime = "openai_realtime"
    case geminiLive = "gemini_live"
    /// On-Mac SFSpeech + AVSpeechSynthesizer (no cloud audio).
    case localMac = "local_mac"
    /// Typed input in the conversation panel (no speech path available).
    case text
}

/// Ephemeral token minted by the hub (`coglet-llm::realtime_token`). The real
/// provider key never reaches the app.
public struct EphemeralRealtimeToken: Equatable, Sendable {
    public var route: VoiceRoute
    public var token: String
    public var expiresAt: Date
    public var model: String
    public var url: String?
    public init(route: VoiceRoute, token: String, expiresAt: Date, model: String, url: String? = nil) {
        self.route = route; self.token = token; self.expiresAt = expiresAt; self.model = model; self.url = url
    }
}

public protocol RealtimeTokenSource: Sendable {
    func mint(route: VoiceRoute) async throws -> EphemeralRealtimeToken
}

/// Chooses the route for the next session. Never silently swaps one cloud
/// provider for another: if the preferred provider fails, the fallback is the
/// local Mac path (or text), and `reason` records why.
@MainActor public final class RealtimeSessionManager {
    public struct Decision: Equatable, Sendable {
        public var route: VoiceRoute
        public var token: EphemeralRealtimeToken?
        public var reason: String?
    }

    public var preferred: VoiceRoute
    public var networkReachable = true
    public var localSpeechAvailable = true
    private let tokens: RealtimeTokenSource
    private let now: () -> Date
    public private(set) var current: Decision?

    public init(preferred: VoiceRoute = .openaiRealtime, tokens: RealtimeTokenSource, now: @escaping () -> Date = Date.init) {
        self.preferred = preferred; self.tokens = tokens; self.now = now
    }

    private var offline: VoiceRoute { localSpeechAvailable ? .localMac : .text }

    public func select() async -> Decision {
        let decision: Decision
        switch preferred {
        case .localMac, .text:
            decision = Decision(route: preferred == .localMac ? offline : .text, token: nil, reason: nil)
        case .openaiRealtime, .geminiLive:
            if !networkReachable {
                decision = Decision(route: offline, token: nil, reason: "offline")
            } else {
                do {
                    let token = try await tokens.mint(route: preferred)
                    if token.route != preferred || token.token.isEmpty || token.expiresAt <= now() {
                        decision = Decision(route: offline, token: nil, reason: "token_invalid")
                    } else {
                        decision = Decision(route: preferred, token: token, reason: nil)
                    }
                } catch {
                    decision = Decision(route: offline, token: nil, reason: "token_unavailable")
                }
            }
        }
        current = decision
        return decision
    }

    /// Reuse a warm token only while it has at least `margin` seconds left.
    public func tokenStillUsable(margin: TimeInterval = 15) -> Bool {
        guard let token = current?.token else { return false }
        return token.expiresAt.timeIntervalSince(now()) > margin
    }
}

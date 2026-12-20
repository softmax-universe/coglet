import Foundation

/// Microphone boundary as seen by WarmEars. Only PushToTalk may call `open`.
@MainActor public protocol WarmEarsMicrophone: AnyObject {
    var isOpen: Bool { get }
}

/// Keeps a realtime transport pre-connected while the user is active so the
/// first PTT turn skips TLS/WebSocket/session setup. Bounded idle TTL
/// (default 120 s). It NEVER opens the microphone: pre-warm only connects the
/// transport; capture still begins on PTT press. Torn down on idle expiry,
/// sleep, or network loss.
@MainActor public final class WarmEarsController {
    public enum State: Equatable, Sendable { case cold, warming, warm, inUse }
    public enum TeardownReason: String, Sendable { case idle, sleep, network, closed }

    public let ttl: TimeInterval
    private let now: () -> TimeInterval
    private let connect: () -> Void
    private let disconnect: (TeardownReason) -> Void
    private weak var microphone: WarmEarsMicrophone?
    public private(set) var state: State = .cold
    public private(set) var lastActivity: TimeInterval
    /// Violations of the no-mic invariant observed during pre-warm (must stay 0).
    public private(set) var micOpenDuringPrewarm = 0

    public init(ttl: TimeInterval = 120, microphone: WarmEarsMicrophone?, now: @escaping () -> TimeInterval,
                connect: @escaping () -> Void, disconnect: @escaping (TeardownReason) -> Void) {
        precondition(ttl > 0 && ttl <= 600)
        self.ttl = ttl; self.microphone = microphone; self.now = now
        self.connect = connect; self.disconnect = disconnect
        lastActivity = now()
    }

    /// User activity (key, pointer, panel focus). Pre-warms if cold.
    public func userActive() {
        lastActivity = now()
        if microphone?.isOpen == true && state != .inUse { micOpenDuringPrewarm += 1 }
        guard state == .cold else { return }
        state = .warming
        connect()
    }
    public func connected() { if state == .warming { state = .warm } }
    /// Pre-warm could not obtain a session (e.g. no token yet). Nothing was
    /// connected, so return to cold without a teardown; a later activity or hub
    /// connection re-warms. Never touches an in-use turn.
    public func warmFailed() { if state == .warming { state = .cold } }
    /// PTT press: the session is handed to the turn; PushToTalk opens the mic.
    public func turnBegan() { lastActivity = now(); state = .inUse }
    public func turnEnded() { lastActivity = now(); if state == .inUse { state = .warm } }

    /// Periodic check; tears down after `ttl` without activity (never mid-turn).
    public func tick() {
        guard state == .warming || state == .warm else { return }
        if microphone?.isOpen == true { micOpenDuringPrewarm += 1 }
        if now() - lastActivity >= ttl { teardown(.idle) }
    }
    /// The provider socket closed by itself (idle retirement). Returns to cold without
    /// a teardown callback (the session already closed); an in-use turn is untouched.
    public func socketClosed() { if state == .warming || state == .warm { state = .cold } }
    public func systemWillSleep() { teardown(.sleep) }
    public func networkLost() { teardown(.network) }
    public func close() { teardown(.closed) }

    private func teardown(_ reason: TeardownReason) {
        guard state != .cold else { return }
        state = .cold
        disconnect(reason)
    }
}

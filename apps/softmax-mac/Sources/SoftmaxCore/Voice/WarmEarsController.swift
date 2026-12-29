import Foundation

/// Microphone boundary as seen by WarmEars. Only PushToTalk may call `open`.
@MainActor public protocol WarmEarsMicrophone: AnyObject {
    var isOpen: Bool { get }
}

/// Pre-connects transport only, never capture. Automatic replacements share a
/// two-attempt budget for one continuous activity window (120 s idle ends it).
@MainActor public final class WarmEarsController {
    public enum State: Equatable, Sendable { case cold, warming, warm, inUse }
    public enum TeardownReason: String, Sendable { case idle, sleep, network, closed }

    public let ttl: TimeInterval
    private let now: () -> TimeInterval
    private let connect: () -> Void
    private let disconnect: (TeardownReason) -> Void
    private let canReconnect: () -> Bool
    private weak var microphone: WarmEarsMicrophone?
    public private(set) var state: State = .cold
    public private(set) var lastActivity: TimeInterval
    private var automaticAttempts = 0
    private var retryAt: TimeInterval?
    private var armed = false
    /// Violations of the no-mic invariant observed during pre-warm (must stay 0).
    public private(set) var micOpenDuringPrewarm = 0

    public init(ttl: TimeInterval = 120, microphone: WarmEarsMicrophone?, now: @escaping () -> TimeInterval,
                canReconnect: @escaping () -> Bool = { true },
                connect: @escaping () -> Void, disconnect: @escaping (TeardownReason) -> Void) {
        precondition(ttl > 0 && ttl <= 600)
        self.ttl = ttl; self.microphone = microphone; self.now = now
        self.canReconnect = canReconnect
        self.connect = connect; self.disconnect = disconnect
        lastActivity = now()
    }

    private func activity() {
        // Repeated focus/menu events and successful connects must not refill the
        // automatic budget. Only a genuinely new idle-separated window does.
        if now() - lastActivity >= ttl { automaticAttempts = 0 }
        lastActivity = now(); armed = true
    }
    /// User activity (key, pointer, panel focus). Pre-warms if cold.
    public func userActive() {
        activity()
        if microphone?.isOpen == true && state != .inUse { micOpenDuringPrewarm += 1 }
        guard state == .cold else { return }
        retryAt = nil; state = .warming
        connect()
    }
    public func connected() { if state == .warming { state = .warm } }
    /// Failure and idle closure use the same bounded, delayed replacement path.
    public func warmFailed() { socketClosed() }
    /// PTT press: the session is handed to the turn; PushToTalk opens the mic.
    public func turnBegan() { activity(); retryAt = nil; state = .inUse }
    public func turnEnded() { activity(); if state == .inUse { state = .warm } }

    /// Periodic check; idle expiry wins over any due retry, never mid-turn.
    public func tick() {
        guard state != .inUse else { return }
        if state == .warming || state == .warm {
            if microphone?.isOpen == true { micOpenDuringPrewarm += 1 }
        }
        guard armed else { return }
        if now() - lastActivity >= ttl { teardown(.idle); return }
        guard state == .cold, let retryAt, now() >= retryAt else { return }
        self.retryAt = nil
        guard canReconnect(), microphone?.isOpen != true else { return }
        automaticAttempts += 1
        state = .warming
        connect()
    }
    /// No synchronous reconnect from a provider callback. The next timer checks
    /// activity, lifecycle, microphone and turn eligibility before doing work.
    public func socketClosed() {
        guard state == .warming || state == .warm else { return }
        state = .cold
        if armed, now() - lastActivity < ttl, automaticAttempts < 2 {
            retryAt = now() + Double(automaticAttempts + 1)
        }
    }
    public func systemWillSleep() { teardown(.sleep) }
    public func networkLost() { teardown(.network) }
    public func close() { teardown(.closed) }

    private func teardown(_ reason: TeardownReason) {
        armed = false; retryAt = nil
        guard state != .cold else { return }
        state = .cold
        disconnect(reason)
    }
}

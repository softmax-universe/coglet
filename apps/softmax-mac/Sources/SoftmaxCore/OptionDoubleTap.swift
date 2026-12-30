import Foundation

/// Clean, same-side Option taps only. Event timestamps and the clock are monotonic.
public struct OptionDoubleTap {
    public static let maximumTapDuration: TimeInterval = 0.250
    public static let maximumTapGap: TimeInterval = 0.350
    public enum Action: Equatable { case none, secondPress, hide, resume }
    private var code: Int?
    private var pressedAt: TimeInterval?
    private var releasedAt: TimeInterval?
    private var second = false
    public init() {}
    public func provisional(at time: TimeInterval) -> Bool {
        if let pressedAt { return time - pressedAt < Self.maximumTapDuration }
        if let releasedAt { return time - releasedAt <= Self.maximumTapGap }
        return false
    }
    public mutating func interrupt() -> Action {
        let action: Action = second && pressedAt != nil ? .resume : .none
        self = Self(); return action
    }
    public mutating func expire(at time: TimeInterval) -> Action {
        guard !provisional(at: time) else { return .none }
        return interrupt()
    }
    public mutating func receive(code: Int, down: Bool, clean: Bool, at time: TimeInterval) -> Action {
        guard clean, code == 58 || code == 61 else { return interrupt() }
        if down {
            let next = self.code == code && releasedAt.map { time >= $0 && time - $0 <= Self.maximumTapGap } == true
            self.code = code; pressedAt = time; releasedAt = nil; second = next
            return next ? .secondPress : .none
        }
        guard self.code == code, let start = pressedAt else { return interrupt() }
        guard time >= start, time - start < Self.maximumTapDuration else { return interrupt() }
        if second { self = Self(); return .hide }
        pressedAt = nil; releasedAt = time
        return .none
    }
}

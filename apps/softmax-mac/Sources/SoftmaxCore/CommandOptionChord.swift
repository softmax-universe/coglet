/// Recognizes a bare Command–Option chord without depending on AppKit.
/// Device-side flag bits are ignored; either side of each modifier works.
public struct CommandOptionChord {
    public enum Action: Equatable { case none, type }
    public static let command: UInt64 = 1 << 20
    public static let option: UInt64 = 1 << 19
    private static let pair = command | option
    private static let forbidden: UInt64 = (1 << 16) | (1 << 17) | (1 << 18) | (1 << 23)
    private var previous: UInt64 = 0
    private var cancelled = false
    private var armed = false
    /// Stays true through the remaining releases, even after a key/click cancels typing.
    public private(set) var suppressesTalk = false

    public init() {}

    public mutating func reset() { self = Self() }

    /// Call on every flagsChanged event, with the macOS virtual key code and raw flags.
    public mutating func receive(code: Int, flags: UInt64) -> Action {
        let held = flags & Self.pair
        let wasArmed = armed
        let modifierKey = [54, 55, 58, 61].contains(code)
        if flags & Self.forbidden != 0 || !modifierKey { cancelled = true }
        if held == Self.pair {
            suppressesTalk = true
            // Do not infer a clean chord from modifiers already held when observation began.
            if previous != 0 && previous != Self.pair && !cancelled { armed = true }
        }
        let action: Action = wasArmed && held != Self.pair && !cancelled ? .type : .none
        if action == .type { armed = false; cancelled = true }
        previous = held
        if held == 0 && flags & Self.forbidden == 0 { reset() }
        return action
    }

    /// Keys and mouse clicks invalidate the whole press, not just the current overlap.
    public mutating func interrupt(flags: UInt64) {
        cancelled = true; armed = false
        previous = flags & Self.pair
        if previous == Self.pair { suppressesTalk = true }
        if previous == 0 { reset() }
    }
}

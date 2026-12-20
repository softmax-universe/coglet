import Foundation
import CoreGraphics

/// The three bear sizes of the Orbit layout (docs/plans/2026-10-14-apple-watch-design.md, "Orbit screen").
public enum BearSize: Int, Comparable, CustomStringConvertible {
    case small = 0, medium = 1, large = 2

    /// Bear diameter in points (on the 46 mm screen the board is drawn for; the view scales by width).
    public var bear: CGFloat { [28, 56, 92][rawValue] }
    /// Speech-wave ring diameter around it.
    public var ring: CGFloat { [36, 66, 112][rawValue] }
    public var description: String { ["small", "medium", "large"][rawValue] }

    public static func < (a: BearSize, b: BearSize) -> Bool { a.rawValue < b.rawValue }
}

/// Picks the bear size from the text on screen. Pure, so the rule is unit-tested:
/// - large (92): asleep / not paired, listening, at most one short line of BB, or 4 s after BB's reply ended;
/// - medium (56, top-left): tool chips, or 2–5 lines of BB;
/// - small (28, in the top bar): more than 5 lines; the text fills the screen and the Crown scrolls it.
public enum BearLayout {
    /// Characters per line of the 14 pt caption on the 46 mm screen (180 pt of text width).
    public static let charsPerLine = 22
    public static let mediumMaxLines = 5
    public static let growBackAfter: TimeInterval = 4

    /// Greedy word wrap at `width` characters (a word longer than a line takes as many lines as it needs).
    public static func lines(_ text: String?, width: Int = charsPerLine) -> Int {
        guard let text = text?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty else { return 0 }
        var lines = 1, used = 0
        for word in text.split(whereSeparator: { $0.isWhitespace }).map(\.count) {
            if used == 0 {
                lines += (word - 1) / width; used = (word - 1) % width + 1
            } else if used + 1 + word <= width {
                used += 1 + word
            } else {
                lines += 1 + (word - 1) / width; used = (word - 1) % width + 1
            }
        }
        return lines
    }

    /// `sinceReplyEnd`: seconds since BB's reply finished (final caption and playback stopped), nil while it is
    /// still going or there is none.
    public static func target(asleep: Bool, bb: String?, chips: Int, sinceReplyEnd: TimeInterval?) -> BearSize {
        if asleep { return .large }
        if let ended = sinceReplyEnd, ended >= growBackAfter { return .large }
        let n = lines(bb)
        if n > mediumMaxLines { return .small }
        if chips > 0 || n >= 2 { return .medium }
        return .large
    }

    /// True when the text ends between words (a shrink may happen now without cutting a word in half).
    public static func endsWord(_ text: String?) -> Bool {
        guard let last = text?.last else { return true }
        return last.isWhitespace || last.isPunctuation
    }
}

/// Holds the current size: grows at once (the target only grows when text goes away or the reply ended 4 s ago),
/// shrinks only at a word boundary so the layout never jumps in the middle of a word.
public struct BearSizer: Equatable {
    public init() {}
    public private(set) var size: BearSize = .large

    @discardableResult
    public mutating func update(target: BearSize, endsWord: Bool) -> BearSize {
        if target < size && !endsWord { return size }
        size = target
        return size
    }
}
import Foundation

/// Ephemeral, operation-fenced listening presentation. Never persisted or delivered as a command.
public struct LiveTranscript: Equatable, Sendable {
    public private(set) var operation: UInt64?
    public private(set) var text = ""
    public private(set) var isListening = false
    public private(set) var isCompleted = false
    public var isVisible: Bool { operation != nil && (isListening || !isCompleted || !text.isEmpty) }
    public var caption: String { text.isEmpty ? "…" : text }
    public init() {}
    private var committedLocal = ""
    private var local = ""
    private var provider = ""
    public mutating func begin(_ operation: UInt64) {
        clear(); self.operation = operation; isListening = true
    }
    /// The provider's own transcription and the recognizer on this Mac both report; whichever
    /// has got further is shown, so a lagging provider does not hold the words back.
    /// Trailing updates after key release continue to land until `complete` or `clear`.
    public mutating func update(_ words: String, operation: UInt64, fromProvider: Bool = false) {
        guard self.operation == operation, !isCompleted else { return }
        let words = String(words.trimmingCharacters(in: .whitespacesAndNewlines).suffix(2048))
        if !isListening && words.isEmpty { return }
        if fromProvider {
            provider = words
        } else if !words.isEmpty {
            // SFSpeechRecognizer resets its transcription across pause/segment boundaries on long turns.
            if local.count >= 12, words.count * 2 <= local.count, !local.hasPrefix(words) {
                committedLocal = Self.joinSegments(committedLocal, local)
            }
            local = words
        } else {
            local = ""
        }
        let fullLocal = String(Self.joinSegments(committedLocal, local).suffix(2048))
        text = provider.count >= fullLocal.count ? provider : fullLocal
    }
    /// Key released: stop showing the live mic state, but keep the bubble visible while trailing words finish.
    public mutating func release() {
        guard operation != nil else { return }
        isListening = false
    }
    /// Authoritative final transcript for the operation; empty clears the bubble (silence).
    /// When `preferLongerExisting` is true (realtime speech-to-speech where `.end` may arrive
    /// before provider input transcription completes), existing captured words are preserved.
    public mutating func complete(_ words: String, operation: UInt64, preferLongerExisting: Bool = false) {
        guard self.operation == operation else { return }
        isListening = false; isCompleted = true
        let words = String(words.trimmingCharacters(in: .whitespacesAndNewlines).suffix(2048))
        if words.isEmpty {
            if preferLongerExisting && !text.isEmpty { return }
            clear(); return
        }
        if preferLongerExisting && text.count > words.count { return }
        text = words; committedLocal = ""; local = words; provider = words
    }
    public mutating func clear(operation: UInt64? = nil) {
        if let operation, self.operation != operation { return }
        self.operation = nil; text = ""; committedLocal = ""; local = ""; provider = ""; isListening = false; isCompleted = false
    }

    private static func joinSegments(_ prefix: String, _ suffix: String) -> String {
        guard !prefix.isEmpty else { return suffix }
        guard !suffix.isEmpty else { return prefix }
        let left = prefix.split(whereSeparator: { $0.isWhitespace })
        let right = suffix.split(whereSeparator: { $0.isWhitespace })
        func key(_ word: Substring) -> String {
            word.trimmingCharacters(in: .punctuationCharacters).lowercased()
        }
        let limit = min(20, left.count, right.count)
        var overlap = 0
        if limit > 0 {
            for size in stride(from: limit, through: 1, by: -1) {
                let a = left.suffix(size).map(key), b = right.prefix(size).map(key)
                if !a.contains(""), a == b { overlap = size; break }
            }
        }
        guard overlap < right.count else { return prefix }
        let start = right[overlap].startIndex
        return prefix + " " + suffix[start...]
    }
}

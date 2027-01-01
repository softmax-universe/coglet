import Foundation

/// Accumulates on-device `SFSpeechRecognizer` transcriptions across pause/segment
/// resets, where Apple's recognizer discards earlier words and starts a fresh
/// `formattedString` after a mid-sentence pause.
public struct SpeechSegmentAccumulator: Equatable, Sendable {
    private var committed = ""
    private var current = ""
    public init() {}

    public var text: String { Self.joinSegments(committed, current) }

    public mutating func update(_ raw: String) {
        let words = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !words.isEmpty else { return }
        if Self.isReset(previous: current, next: words) {
            committed = Self.joinSegments(committed, current)
        }
        current = words
    }

    public mutating func reset() {
        committed = ""; current = ""
    }

    private static func isReset(previous: String, next: String) -> Bool {
        guard !previous.isEmpty else { return false }
        let prevWords = normalizedWords(previous)
        let nextWords = normalizedWords(next)
        guard !prevWords.isEmpty, !nextWords.isEmpty else { return false }
        // Classic length-drop reset on long turns.
        if previous.count >= 12, next.count * 2 <= previous.count, !previous.hasPrefix(next) {
            return true
        }
        // Pause-boundary reset where the new segment may be shorter OR longer than
        // the previous segment: requires at least 2 words in `previous` so single-word
        // revisions ("hey" -> "hi") stay in-place, and checks that `next` neither
        // starts with the same leading word/contraction prefix, nor revises only
        // the leading word ("Hey Pebble" -> "Hi Pebble"), nor contains `previous`.
        guard prevWords.count >= 2 else { return false }
        if sharesLeadingWord(prevWords[0], nextWords[0]) { return false }
        if nextWords.count >= prevWords.count,
           Array(prevWords.dropFirst()) == Array(nextWords[1..<prevWords.count]) {
            return false
        }
        if containsSubsequence(nextWords, prevWords) { return false }
        return true
    }

    private static func normalizedWords(_ text: String) -> [String] {
        text.split(whereSeparator: { $0.isWhitespace })
            .map { $0.trimmingCharacters(in: .punctuationCharacters).lowercased() }
            .filter { !$0.isEmpty }
    }

    private static func sharesLeadingWord(_ a: String, _ b: String) -> Bool {
        if a == b { return true }
        // Handle contractions/revisions like "i" <-> "i'm", "it" <-> "it's", "dont" <-> "don't".
        let hasApostrophe = a.contains("'") || a.contains("’") || b.contains("'") || b.contains("’")
        let sa = a.replacingOccurrences(of: "'", with: "").replacingOccurrences(of: "’", with: "")
        let sb = b.replacingOccurrences(of: "'", with: "").replacingOccurrences(of: "’", with: "")
        if sa == sb { return true }
        let minLen = min(sa.count, sb.count)
        let threshold = hasApostrophe ? 1 : 2
        return minLen >= threshold && (sa.hasPrefix(sb) || sb.hasPrefix(sa))
    }

    private static func containsSubsequence(_ haystack: [String], _ needle: [String]) -> Bool {
        guard !needle.isEmpty, needle.count <= haystack.count else { return false }
        for start in 0...(haystack.count - needle.count) {
            if Array(haystack[start..<(start + needle.count)]) == needle { return true }
        }
        return false
    }

    public static func joinSegments(_ prefix: String, _ suffix: String) -> String {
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

/// Ephemeral, operation-fenced listening presentation. Never persisted or delivered as a command.
public struct LiveTranscript: Equatable, Sendable {
    public private(set) var operation: UInt64?
    public private(set) var text = ""
    public private(set) var isListening = false
    public private(set) var isCompleted = false
    public var isVisible: Bool { operation != nil && (isListening || !isCompleted || !text.isEmpty) }
    public var caption: String { text.isEmpty ? "…" : text }
    public init() {}
    private var local = SpeechSegmentAccumulator()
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
            local.update(words)
        }
        let fullLocal = String(local.text.suffix(2048))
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
        text = words; local.reset(); local.update(words); provider = words
    }
    public mutating func clear(operation: UInt64? = nil) {
        if let operation, self.operation != operation { return }
        self.operation = nil; text = ""; local.reset(); provider = ""; isListening = false; isCompleted = false
    }
}

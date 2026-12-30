import Foundation

/// Ephemeral, operation-fenced listening presentation. Never persisted or delivered as a command.
public struct LiveTranscript: Equatable, Sendable {
    public private(set) var operation: UInt64?
    public private(set) var text = ""
    public private(set) var isListening = false
    public var isVisible: Bool { operation != nil && (isListening || !text.isEmpty) }
    public var caption: String { text.isEmpty ? "Listening…" : text }
    public init() {}
    private var local = ""
    private var provider = ""
    public mutating func begin(_ operation: UInt64) {
        clear(); self.operation = operation; isListening = true
    }
    /// The provider's own transcription and the recognizer on this Mac both report; whichever
    /// has got further is shown, so a lagging provider does not hold the words back.
    public mutating func update(_ words: String, operation: UInt64, fromProvider: Bool = false) {
        guard self.operation == operation, isListening else { return }
        let words = String(words.trimmingCharacters(in: .whitespacesAndNewlines).suffix(2048))
        if fromProvider { provider = words } else { local = words }
        text = provider.count >= local.count ? provider : local
    }
    public mutating func release() { isListening = false; if text.isEmpty { clear() } }
    public mutating func clear() { operation = nil; text = ""; local = ""; provider = ""; isListening = false }
}

import Foundation

/// Ephemeral, operation-fenced listening presentation. Never persisted or delivered as a command.
public struct LiveTranscript: Equatable, Sendable {
    public private(set) var operation: UInt64?
    public private(set) var text = ""
    public private(set) var isListening = false
    public var isVisible: Bool { operation != nil && (isListening || !text.isEmpty) }
    public var caption: String { text.isEmpty ? "Listening…" : text }
    public init() {}
    public mutating func begin(_ operation: UInt64) {
        self.operation = operation; text = ""; isListening = true
    }
    public mutating func update(_ text: String, operation: UInt64) {
        guard self.operation == operation, isListening else { return }
        self.text = String(text.trimmingCharacters(in: .whitespacesAndNewlines).suffix(2048))
    }
    public mutating func release() { isListening = false; if text.isEmpty { clear() } }
    public mutating func clear() { operation = nil; text = ""; isListening = false }
}

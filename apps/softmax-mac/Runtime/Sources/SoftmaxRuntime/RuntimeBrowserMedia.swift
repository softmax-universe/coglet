import Foundation

/// Closed ordinary media only. There is deliberately no raw provider envelope,
/// tool result, injected text, caller-chosen tool schema or final-result writer.
public enum RuntimeBrowserMediaCommand: Encodable, Sendable {
    case setup(model: String, instructions: String, voice: String?)
    case begin
    case audio(pcm16: Data)
    case commit
    case cancel
    case truncate(item: String, playedMS: UInt32)

    private enum Keys: String, CodingKey { case kind, model, instructions, voice, pcm16, item, played_ms }
    public func encode(to encoder: any Encoder) throws {
        var c = encoder.container(keyedBy: Keys.self)
        switch self {
        case let .setup(model, instructions, voice):
            try c.encode("setup", forKey: .kind); try c.encode(model, forKey: .model)
            try c.encode(instructions, forKey: .instructions); try c.encodeIfPresent(voice, forKey: .voice)
        case .begin: try c.encode("begin", forKey: .kind)
        case let .audio(pcm16):
            guard !pcm16.isEmpty, pcm16.count <= 9600, pcm16.count % 2 == 0 else {
                throw HostFailure("Original browser PCM16 frame refused")
            }
            try c.encode("audio", forKey: .kind); try c.encode(pcm16.base64EncodedString(), forKey: .pcm16)
        case .commit: try c.encode("commit", forKey: .kind)
        case .cancel: try c.encode("cancel", forKey: .kind)
        case let .truncate(item, playedMS):
            try c.encode("truncate", forKey: .kind); try c.encode(item, forKey: .item); try c.encode(playedMS, forKey: .played_ms)
        }
    }
}

public enum RuntimeBrowserDecision: Sendable { case execution, disclosure }
public struct RuntimeBrowserPendingDecisions: Sendable, Equatable {
    public let execution: [String]
    public let disclosure: [String]
}

/// Bounded reassembly of the original recipient's UTF-8 chunks. A nil result
/// means either no original message or a retained incomplete message, never a
/// fabricated provider notification. The child observed calls BEFORE delivery.
struct RuntimeBrowserMediaReceiver {
    private var partial = ""
    private var continuing = false
    mutating func consume(_ data: Data) throws -> String? {
        if data == Data("null".utf8) {
            guard !continuing else { throw HostFailure("Original browser media truncated") }
            return nil
        }
        struct Chunk: Decodable { let text: String; let more: Bool }
        let chunk = try JSONDecoder().decode(Chunk.self, from: data)
        guard !chunk.text.isEmpty, chunk.text.utf8.count <= 2048,
              partial.utf8.count + chunk.text.utf8.count <= 1_048_576 else {
            throw HostFailure("Original browser media exceeded bound")
        }
        partial += chunk.text; continuing = chunk.more
        if continuing { return nil }
        let message = partial; partial = ""; return message
    }
}

import Foundation

/// A transient attachment, never persisted or included in conversation history.
/// Matches the Cogent question's `image: {type, data}` representation.
public struct ConversationImage: Equatable, Sendable, Encodable, CustomDebugStringConvertible {
    public var debugDescription: String { "ConversationImage(\(type), \(data.count) base64 bytes)" }
    public static let maximumBase64Bytes = 160 * 1024
    public let type: String
    public let data: String
    public init(type: String, bytes: Data) throws {
        let encoded = bytes.base64EncodedString()
        guard !bytes.isEmpty, encoded.utf8.count <= Self.maximumBase64Bytes else {
            throw Failure.tooLarge
        }
        let valid: Bool
        switch type {
        case "image/png": valid = bytes.starts(with: [137, 80, 78, 71, 13, 10, 26, 10])
        case "image/jpeg": valid = bytes.starts(with: [255, 216, 255])
        case "image/gif": valid = bytes.starts(with: Data("GIF87a".utf8)) || bytes.starts(with: Data("GIF89a".utf8))
        case "image/webp": valid = bytes.starts(with: Data("RIFF".utf8)) && bytes.count >= 12 && bytes.subdata(in: 8..<12) == Data("WEBP".utf8)
        default: valid = false
        }
        guard valid else { throw Failure.unsupported }
        self.type = type; self.data = encoded
    }
    public var wire: [String: String] { ["type": type, "data": data] }
    public enum Failure: Error { case tooLarge, unsupported }
}

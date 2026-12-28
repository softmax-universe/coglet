import Foundation

/// Whole-request ASCII grammar only. Never extracts a command from surrounding prose.
public enum LocalBrowserScrollIntent: String, Equatable, Sendable {
    case up, down
    public var dy: Int { self == .up ? -600 : 600 }

    public static func parse(_ request: String) -> Self? {
        guard request.utf8.count <= 64,
              request.utf8.allSatisfy({ (32...126).contains($0) }) else { return nil }
        var text = request.trimmingCharacters(in: .init(charactersIn: " ")).lowercased()
        if text.hasSuffix(".") { text.removeLast() }
        switch text {
        case "scroll up", "scroll the page up": return .up
        case "scroll down", "scroll the page down": return .down
        default: return nil
        }
    }
}

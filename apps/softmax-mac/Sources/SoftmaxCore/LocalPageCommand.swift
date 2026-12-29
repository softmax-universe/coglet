import Foundation

/// An exact whole-request grammar, never instructions extracted from page content.
/// These temporary edits use the extension's existing edit/undo implementation.
public enum LocalPageCommand: String, CaseIterable, Equatable, Sendable {
    case dark, normal, undo, larger, smaller

    public static func parse(_ request: String) -> Self? {
        guard request.utf8.count <= 96,
              request.utf8.allSatisfy({ (32...126).contains($0) }) else { return nil }
        var text = request.trimmingCharacters(in: .init(charactersIn: " ")).lowercased()
        if text.hasSuffix(".") { text.removeLast() }
        switch text {
        case "dark mode", "turn on dark mode", "make the page dark", "make this page dark": return .dark
        case "turn off dark mode", "dark mode off", "restore the page colors": return .normal
        case "undo the last change", "undo the last page change": return .undo
        case "larger text", "make the text larger", "make the page text larger": return .larger
        case "smaller text", "make the text smaller", "make the page text smaller": return .smaller
        default: return nil
        }
    }

    /// Only host-owned constants cross the adapter boundary. No script, selector or
    /// operation name can come from the request, a page, or a model.
    public var edit: [String: Any] {
        switch self {
        case .dark: return ["kind": "look", "look": "dark"]
        case .normal: return ["kind": "look", "look": "normal"]
        case .undo: return ["kind": "undo", "steps": 1]
        // Fixed presets, not cumulative zoom. Both remain ordinary undoable edits.
        case .larger: return ["kind": "css", "css": "body{zoom:1.25}"]
        case .smaller: return ["kind": "css", "css": "body{zoom:0.8}"]
        }
    }
}
